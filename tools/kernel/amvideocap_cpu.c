// SPDX-License-Identifier: GPL-2.0
/*
 * /dev/amvideocap_cpu: a picture of the frame on the video layer for the frames
 * that /dev/amvideocap0 cannot read.
 *
 * The stock driver takes the canvas numbers from the VD1 register, which a
 * video layer with a linear MIF does not write, and the GE2D engine has no
 * 10-bit input. This device reads the frame the video layer holds from the
 * vframe itself (canvas numbers, or the plane addresses of canvas0_config when
 * the decoder gives no canvases) and converts it on the CPU. It speaks the
 * stock ioctls: width, height, wait in ms, capture point; then read() returns
 * width x height x 3 bytes, blue first.
 */
#include <linux/module.h>
#include <linux/miscdevice.h>
#include <linux/fs.h>
#include <linux/uaccess.h>
#include <linux/slab.h>
#include <linux/vmalloc.h>
#include <linux/mutex.h>
#include <linux/delay.h>
#include <linux/kprobes.h>
#include <linux/io.h>
#include <asm/io.h>
#include <linux/mm.h>
#include <linux/sizes.h>
#include <linux/dma-mapping.h>
#include <linux/ktime.h>
#include <linux/amlogic/media/vfm/vframe.h>
#include <linux/amlogic/media/canvas/canvas.h>

#include "amvideocap_cpu.h"

#define AC_MAGIC 'V'
#define AMCAP_IOW_WIDTH	_IOW(AC_MAGIC, 0x02, int)
#define AMCAP_IOW_HEIGHT _IOW(AC_MAGIC, 0x03, int)
#define AMCAP_IOW_WAIT_MAX_MS _IOW(AC_MAGIC, 0x05, u64)
#define AMCAP_IOW_AT_FLAGS _IOW(AC_MAGIC, 0x06, int)
#define AMCAP_IOR_SRC_WIDTH _IOR(AC_MAGIC, 0x21, int)
#define AMCAP_IOR_SRC_HEIGHT _IOR(AC_MAGIC, 0x22, int)
#define AMCAP_IOR_STATE _IOR(AC_MAGIC, 0x31, int)
#define AMCAP_STATE_INIT 0
#define AMCAP_STATE_FINISHED 300
#define AMCAP_STATE_ERROR 0xffff

#define AMCAP_MAX_PIXELS (1920 * 1080)

typedef int (*cur_frame_fn)(struct vframe_s **vf, int *canvas_index);

static cur_frame_fn get_cur_frame;
static struct device *cap_dev;
static DEFINE_MUTEX(cap_lock);

struct cap_file {
	u32 width;
	u32 height;
	u64 wait_ms;
	u8 *rgb;
	size_t rgb_len;
	u64 last_key;
	u32 src_width;
	u32 src_height;
	int state;
};

/* The fields of the frame the conversion needs, copied while the frame is on the layer. */
struct snap {
	u32 type;
	u32 width;
	u32 height;
	u32 bitdepth;
	u32 canvas0_addr;
	u32 plane_num;
	u32 signal_type;
	u64 pts_us64;
	struct canvas_config_s cfg[3];
};

static int take_snap(struct snap *s)
{
	struct vframe_s *vf = NULL;
	int idx = 0;
	int i;

	if (get_cur_frame(&vf, &idx) || !vf)
		return -ENODATA;
	s->type = vf->type;
	s->width = vf->width;
	s->height = vf->height;
	s->bitdepth = vf->bitdepth;
	s->canvas0_addr = vf->canvas0Addr;
	s->plane_num = vf->plane_num;
	s->signal_type = vf->signal_type;
	s->pts_us64 = vf->pts_us64;
	for (i = 0; i < 3; i++)
		s->cfg[i] = vf->canvas0_config[i];
	return 0;
}

static u64 snap_key(const struct snap *s)
{
	u64 k = s->pts_us64;

	k ^= (u64)s->cfg[0].phy_addr * 0x9e3779b97f4a7c15ULL;
	k ^= (u64)s->canvas0_addr << 32;
	return k;
}

/*
 * Maps a plane of the frame for reading. Memory the kernel maps (also reserved ranges) is read through the linear
 * mapping and its stale cache lines are dropped afterwards; memory it does not map gets a write-combining mapping,
 * which is not cached.
 */
static void *map_plane(phys_addr_t addr, size_t len, bool *linear)
{
	if (pfn_is_map_memory(PHYS_PFN(addr)) && pfn_is_map_memory(PHYS_PFN(addr + len - 1))) {
		*linear = true;
		return phys_to_virt(addr);
	}
	*linear = false;
	return ioremap_wc(addr, len);
}

static void unmap_plane(void *va, size_t len, bool linear)
{
	if (!va)
		return;
	if (linear) {
		/* the decoder wrote the frame behind the cache: drop stale lines */
		dma_addr_t h = dma_map_single(cap_dev, va, len, DMA_FROM_DEVICE);

		if (!dma_mapping_error(cap_dev, h))
			dma_unmap_single(cap_dev, h, len, DMA_FROM_DEVICE);
	} else {
		iounmap((void __iomem *)va);
	}
}

static int plane_from_canvas(u32 index, struct amcap_plane *p, phys_addr_t *addr)
{
	struct canvas_s cs;

	canvas_read(index, &cs);
	if (!cs.addr || !cs.width || !cs.height)
		return -EINVAL;
	*addr = cs.addr;
	p->stride = cs.width;
	p->height = cs.height;
	p->blk = cs.blkmode;
	return 0;
}

static int convert_snap(const struct snap *s, u8 *dst, u32 dw, u32 dh)
{
	struct amcap_frame f = { .width = s->width, .height = s->height };
	phys_addr_t ya, uva;
	size_t ylen, uvlen;
	bool ylinear = false, uvlinear = false;
	void *yv, *uvv;
	int ret;

	if (s->type & (VIDTYPE_VIU_422 | VIDTYPE_VIU_444 | VIDTYPE_VIU_SINGLE_PLANE | VIDTYPE_RGB_444))
		return -EOPNOTSUPP;
	if (!(s->type & (VIDTYPE_VIU_NV12 | VIDTYPE_VIU_NV21 | VIDTYPE_VIU_FIELD)))
		return -EOPNOTSUPP;

	if (s->canvas0_addr == (u32)-1) {
		/*
		 * A compressed (AFBC) frame carries a linear copy in these planes when the decoder double-writes
		 * (double_write_mode 3 gives a quarter-size copy); without planes it cannot be read.
		 */
		if (s->plane_num < 2 || !s->cfg[0].phy_addr || !s->cfg[1].phy_addr)
			return -EOPNOTSUPP;
		ya = s->cfg[0].phy_addr;
		uva = s->cfg[1].phy_addr;
		f.y.stride = s->cfg[0].width;
		f.y.height = s->cfg[0].height;
		f.y.blk = s->cfg[0].block_mode;
		f.uv.stride = s->cfg[1].width;
		f.uv.height = (s->cfg[1].height + 1) / 2;
		f.uv.blk = s->cfg[1].block_mode;
		f.p010 = s->cfg[0].bit_depth != 0;
		/* a P010 canvas that states its width in samples */
		if (f.p010 && f.y.stride < s->width * 2) {
			f.y.stride *= 2;
			f.uv.stride *= 2;
		}
	} else {
		if (s->type & VIDTYPE_COMPRESS)
			return -EOPNOTSUPP;
		if ((s->bitdepth & BITDEPTH_YMASK) != BITDEPTH_Y8)
			return -EOPNOTSUPP;
		ret = plane_from_canvas(s->canvas0_addr & 0xff, &f.y, &ya);
		if (!ret)
			ret = plane_from_canvas((s->canvas0_addr >> 8) & 0xff, &f.uv, &uva);
		if (ret)
			return ret;
	}
	if (f.y.blk > AMCAP_BLK_64X32 || f.uv.blk > AMCAP_BLK_64X32)
		return -EOPNOTSUPP;

	f.vu = !!(s->type & VIDTYPE_VIU_NV21);
	f.full_range = (s->signal_type >> 25) & 1;
	switch (s->signal_type & 0xff) {
	case 9:
	case 10:
		f.matrix = AMCAP_MATRIX_BT2020;
		break;
	case 1:
		f.matrix = AMCAP_MATRIX_BT709;
		break;
	case 3:
	case 5:
	case 6:
		f.matrix = AMCAP_MATRIX_BT601;
		break;
	default:
		f.matrix = s->height >= 720 ? AMCAP_MATRIX_BT709 : AMCAP_MATRIX_BT601;
	}

	ylen = amcap_plane_bytes(&f.y);
	uvlen = amcap_plane_bytes(&f.uv);
	if (!ylen || ylen > SZ_64M || uvlen > SZ_64M)
		return -EINVAL;
	yv = map_plane(ya, ylen, &ylinear);
	uvv = map_plane(uva, uvlen, &uvlinear);
	if (!yv || !uvv) {
		unmap_plane(yv, ylen, ylinear);
		unmap_plane(uvv, uvlen, uvlinear);
		return -ENOMEM;
	}
	f.y.base = yv;
	f.uv.base = uvv;
	ret = amcap_convert(&f, dst, dw, dh);
	unmap_plane(yv, ylen, ylinear);
	unmap_plane(uvv, uvlen, uvlinear);
	return ret;
}

static int capture(struct cap_file *c)
{
	struct snap s, s2;
	u64 deadline_ns;
	size_t need = (size_t)c->width * c->height * 3;
	int ret;

	if (!c->width || !c->height || (size_t)c->width * c->height > AMCAP_MAX_PIXELS)
		return -EINVAL;
	if (c->rgb_len != need) {
		vfree(c->rgb);
		c->rgb = vmalloc(need);
		c->rgb_len = c->rgb ? need : 0;
		if (!c->rgb)
			return -ENOMEM;
	}

	deadline_ns = ktime_get_ns() + c->wait_ms * NSEC_PER_MSEC;
	for (;;) {
		ret = take_snap(&s);
		if (!ret && (!c->wait_ms || snap_key(&s) != c->last_key))
			break;
		if (c->wait_ms == 0 || ktime_get_ns() >= deadline_ns) {
			if (ret)
				return ret;
			break;
		}
		if (msleep_interruptible(3))
			return -EINTR;
	}
	/* a frame that changed under the conversion is read again */
	ret = convert_snap(&s, c->rgb, c->width, c->height);
	if (!ret && take_snap(&s2) == 0 && snap_key(&s2) != snap_key(&s))
		ret = convert_snap(&s2, c->rgb, c->width, c->height);
	if (!ret) {
		c->last_key = snap_key(&s);
		c->src_width = s.width;
		c->src_height = s.height;
	}
	c->state = ret ? AMCAP_STATE_ERROR : AMCAP_STATE_FINISHED;
	return ret;
}

static int cap_open(struct inode *inode, struct file *file)
{
	struct cap_file *c = kzalloc(sizeof(*c), GFP_KERNEL);

	if (!c)
		return -ENOMEM;
	c->width = 480;
	c->height = 270;
	file->private_data = c;
	return 0;
}

static int cap_release(struct inode *inode, struct file *file)
{
	struct cap_file *c = file->private_data;

	vfree(c->rgb);
	kfree(c);
	return 0;
}

static long cap_ioctl(struct file *file, unsigned int cmd, unsigned long arg)
{
	struct cap_file *c = file->private_data;

	switch (cmd) {
	case AMCAP_IOW_WIDTH:
		c->width = arg;
		return 0;
	case AMCAP_IOW_HEIGHT:
		c->height = arg;
		return 0;
	case AMCAP_IOW_WAIT_MAX_MS:
		c->wait_ms = arg;
		return 0;
	case AMCAP_IOW_AT_FLAGS:
		return 0;
	case AMCAP_IOR_SRC_WIDTH:
		return put_user(c->src_width, (u32 __user *)arg);
	case AMCAP_IOR_SRC_HEIGHT:
		return put_user(c->src_height, (u32 __user *)arg);
	case AMCAP_IOR_STATE:
		return put_user(c->state, (int __user *)arg);
	}
	return -ENOTTY;
}

static ssize_t cap_read(struct file *file, char __user *buf, size_t count, loff_t *ppos)
{
	struct cap_file *c = file->private_data;
	ssize_t ret;

	mutex_lock(&cap_lock);
	if (*ppos == 0) {
		ret = capture(c);
		if (ret)
			goto out;
	}
	if (!c->rgb || *ppos >= c->rgb_len) {
		ret = 0;
		goto out;
	}
	ret = min_t(size_t, count, c->rgb_len - *ppos);
	if (copy_to_user(buf, c->rgb + *ppos, ret)) {
		ret = -EFAULT;
		goto out;
	}
	*ppos += ret;
out:
	mutex_unlock(&cap_lock);
	return ret;
}

static const struct file_operations cap_fops = {
	.owner = THIS_MODULE,
	.open = cap_open,
	.release = cap_release,
	.read = cap_read,
	.unlocked_ioctl = cap_ioctl,
	.compat_ioctl = cap_ioctl,
};

static struct miscdevice cap_misc = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "amvideocap_cpu",
	.fops = &cap_fops,
};

/* The video sink does not export the function that gives the frame on the layer. */
static cur_frame_fn find_cur_frame(void)
{
	struct kprobe kp = { .symbol_name = "ext_get_cur_video_frame" };
	cur_frame_fn fn;

	if (register_kprobe(&kp))
		return NULL;
	fn = (cur_frame_fn)kp.addr;
	unregister_kprobe(&kp);
	return fn;
}

static int __init cap_init(void)
{
	int ret;

	get_cur_frame = find_cur_frame();
	if (!get_cur_frame) {
		pr_err("amvideocap_cpu: ext_get_cur_video_frame not found\n");
		return -ENOENT;
	}
	ret = misc_register(&cap_misc);
	if (ret)
		return ret;
	cap_dev = cap_misc.this_device;
	cap_dev->coherent_dma_mask = DMA_BIT_MASK(40);
	cap_dev->dma_mask = &cap_dev->coherent_dma_mask;
	return 0;
}

static void __exit cap_exit(void)
{
	misc_deregister(&cap_misc);
}

module_init(cap_init);
module_exit(cap_exit);
MODULE_DESCRIPTION("CPU read of the frame on the video layer");
MODULE_LICENSE("GPL");
MODULE_AUTHOR("Thomas Stahl <me@tmmy.cc>");
