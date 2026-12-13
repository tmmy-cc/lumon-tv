// SPDX-License-Identifier: GPL-2.0
/*
 * Exports the planes of the frame on the video layer as dma-bufs, so that the GPU reads the decoder's own buffer.
 *
 * The frame comes from ext_get_cur_video_frame, as in amvideocap_cpu. With double_write_mode 3 the decoder gives
 * every frame an uncompressed 8-bit NV12/NV21 copy in canvas0_config. The dma-buf holds a reference on each page of a
 * plane, so the pages are not given to anyone else while the GPU maps them; only pages that no one else uses (no
 * mapping, no page cache, no slab, no user memory) are accepted.
 */
#include <linux/module.h>
#include <linux/miscdevice.h>
#include <linux/fs.h>
#include <linux/uaccess.h>
#include <linux/slab.h>
#include <linux/mm.h>
#include <linux/delay.h>
#include <linux/kprobes.h>
#include <linux/dma-buf.h>
#include <linux/dma-mapping.h>
#include <linux/scatterlist.h>
#include <linux/page_ref.h>
#include <linux/pagemap.h>
#include <linux/ktime.h>
#include <linux/file.h>
#include <linux/sched/signal.h>
#include <linux/sizes.h>
#include <linux/amlogic/media/vfm/vframe.h>

#include "vframe_dmabuf.h"

#define VFD_MAX_WIDTH 1920
#define VFD_MAX_HEIGHT 1088
#define VFD_MAX_EXPORTS 16

typedef int (*cur_frame_fn)(struct vframe_s **vf, int *canvas_index);
typedef struct vframe_s *(*vf_peek_fn)(const char *receiver);

static cur_frame_fn get_cur_frame;
static vf_peek_fn peek_frame;
static atomic_t exports = ATOMIC_INIT(0);

struct snap {
	u32 type;
	u32 width;
	u32 height;
	u32 comp_width;
	u32 comp_height;
	u32 canvas0_addr;
	u32 plane_num;
	u32 signal_type;
	u64 pts_us64;
	struct canvas_config_s cfg[2];
};

static int check_snap(const struct snap *s);

static void fill_snap(struct snap *s, const struct vframe_s *vf)
{
	s->type = vf->type;
	s->width = vf->width;
	s->height = vf->height;
	s->comp_width = vf->compWidth;
	s->comp_height = vf->compHeight;
	s->canvas0_addr = vf->canvas0Addr;
	s->plane_num = vf->plane_num;
	s->signal_type = vf->signal_type;
	s->pts_us64 = vf->pts_us64;
	s->cfg[0] = vf->canvas0_config[0];
	s->cfg[1] = vf->canvas0_config[1];
}

/*
 * Prefer the next frame already queued in amvideo's VFM input: it was queued
 * right after the previous vsync and will scan out on VD0 at the upcoming
 * vsync, giving the compositor a full refresh period to render the glass
 * backdrop so VD0 and OSD flip on the same vsync. Fall back to the currently
 * displayed frame when nothing is queued (e.g. paused).
 */
static int take_snap(struct snap *s)
{
	struct vframe_s *vf = NULL;
	int idx = 0;

	if (peek_frame) {
		vf = peek_frame("amvideo");
		if (vf) {
			fill_snap(s, vf);
			if (!check_snap(s))
				return 0;
			vf = NULL;
		}
	}
	if (get_cur_frame(&vf, &idx) || !vf)
		return -ENODATA;
	fill_snap(s, vf);
	return 0;
}

static bool same_frame(const struct snap *a, const struct snap *b)
{
	return a->pts_us64 == b->pts_us64 && a->cfg[0].phy_addr == b->cfg[0].phy_addr &&
	       a->cfg[1].phy_addr == b->cfg[1].phy_addr;
}

/* Checks that the frame has two readable 8-bit linear planes of a size that is served. */
static int check_snap(const struct snap *s)
{
	if (s->type & (VIDTYPE_VIU_422 | VIDTYPE_VIU_444 | VIDTYPE_VIU_SINGLE_PLANE | VIDTYPE_RGB_444))
		return -EOPNOTSUPP;
	if (s->canvas0_addr != (u32)-1 || s->plane_num < 2 || !s->cfg[0].phy_addr || !s->cfg[1].phy_addr)
		return -EOPNOTSUPP;
	if (s->cfg[0].bit_depth || s->cfg[1].bit_depth || s->cfg[0].block_mode || s->cfg[1].block_mode)
		return -EOPNOTSUPP;
	if (!s->width || !s->height || s->width > VFD_MAX_WIDTH || s->height > VFD_MAX_HEIGHT ||
	    (s->width | s->height) & 1)
		return -EOPNOTSUPP;
	if (s->cfg[0].width < s->width || s->cfg[1].width != s->cfg[0].width || s->cfg[0].height < s->height)
		return -EOPNOTSUPP;
	return 0;
}

/* One exported plane: the pages it covers, each held with a reference. */
struct plane_buf {
	struct page **pages;
	unsigned int npages;
};

static void drop_pages(struct page **pages, unsigned int n)
{
	unsigned int i;

	for (i = 0; i < n; i++)
		put_page(pages[i]);
}

/* A page that only the decoder uses: allocated, not in a mapping, not user memory, not the page cache, not slab. */
static bool page_is_codec_memory(struct page *page)
{
	return !PageSlab(page) && !PageAnon(page) && !PageLRU(page) && !page->mapping && !PageCompound(page) &&
	       !PageBuddy(page);
}

static struct sg_table *vfd_map(struct dma_buf_attachment *attach, enum dma_data_direction dir)
{
	struct plane_buf *pb = attach->dmabuf->priv;
	struct sg_table *sgt;
	struct scatterlist *sg;
	unsigned int i, start = 0;
	int ret;

	sgt = kzalloc(sizeof(*sgt), GFP_KERNEL);
	if (!sgt)
		return ERR_PTR(-ENOMEM);
	/* the pages of a plane are consecutive: one entry per run */
	for (i = 1, start = 0; i <= pb->npages; i++)
		if (i == pb->npages || page_to_pfn(pb->pages[i]) != page_to_pfn(pb->pages[i - 1]) + 1)
			start++;
	ret = sg_alloc_table(sgt, start, GFP_KERNEL);
	if (ret) {
		kfree(sgt);
		return ERR_PTR(ret);
	}
	sg = sgt->sgl;
	for (i = 1, start = 0; i <= pb->npages; i++) {
		if (i == pb->npages || page_to_pfn(pb->pages[i]) != page_to_pfn(pb->pages[i - 1]) + 1) {
			sg_set_page(sg, pb->pages[start], (i - start) * PAGE_SIZE, 0);
			sg = sg_next(sg);
			start = i;
		}
	}
	/* the decoder writes the frame through its own DMA, the CPU never touches it: no cache maintenance */
	ret = dma_map_sgtable(attach->dev, sgt, dir, DMA_ATTR_SKIP_CPU_SYNC);
	if (ret) {
		sg_free_table(sgt);
		kfree(sgt);
		return ERR_PTR(ret);
	}
	return sgt;
}

static void vfd_unmap(struct dma_buf_attachment *attach, struct sg_table *sgt, enum dma_data_direction dir)
{
	dma_unmap_sgtable(attach->dev, sgt, dir, DMA_ATTR_SKIP_CPU_SYNC);
	sg_free_table(sgt);
	kfree(sgt);
}

static void vfd_release(struct dma_buf *buf)
{
	struct plane_buf *pb = buf->priv;

	drop_pages(pb->pages, pb->npages);
	kvfree(pb->pages);
	kfree(pb);
	atomic_dec(&exports);
}

static const struct dma_buf_ops vfd_ops = {
	.map_dma_buf = vfd_map,
	.unmap_dma_buf = vfd_unmap,
	.release = vfd_release,
};

/* Exports `bytes` at `phys` as a dma-buf; *offset is the start of the plane inside it. */
static struct dma_buf *export_plane(u64 phys, u32 bytes, u32 *offset, u32 *size)
{
	DEFINE_DMA_BUF_EXPORT_INFO(info);
	struct plane_buf *pb;
	struct dma_buf *buf;
	unsigned long first = phys >> PAGE_SHIFT;
	unsigned int in_page = phys & (PAGE_SIZE - 1);
	unsigned int n = DIV_ROUND_UP(in_page + bytes, PAGE_SIZE), i;
	int err = -ENOMEM;

	if (atomic_inc_return(&exports) > VFD_MAX_EXPORTS) {
		atomic_dec(&exports);
		return ERR_PTR(-EBUSY);
	}
	pb = kzalloc(sizeof(*pb), GFP_KERNEL);
	if (!pb)
		goto fail_count;
	pb->pages = kvmalloc_array(n, sizeof(*pb->pages), GFP_KERNEL);
	if (!pb->pages)
		goto fail_pb;
	for (i = 0; i < n; i++) {
		struct page *page;

		err = -EAGAIN;
		if (!pfn_valid(first + i)) {
			pr_info_ratelimited("vframe_dmabuf: pfn %#lx has no struct page\n", first + i);
			goto fail_pages;
		}
		page = pfn_to_page(first + i);
		if (!page_ref_add_unless(page, 1, 0)) {
			pr_info_ratelimited("vframe_dmabuf: pfn %#lx is free\n", first + i);
			goto fail_pages;
		}
		pb->pages[i] = page;
		pb->npages = i + 1;
		if (!page_is_codec_memory(page)) {
			pr_info_ratelimited("vframe_dmabuf: pfn %#lx belongs to someone else: flags %#lx refs %d mapping %p\n",
					    first + i, page->flags, page_ref_count(page), page->mapping);
			goto fail_pages;
		}
	}
	info.ops = &vfd_ops;
	info.size = (size_t)n * PAGE_SIZE;
	info.flags = O_RDONLY | O_CLOEXEC;
	info.priv = pb;
	info.owner = THIS_MODULE;
	info.exp_name = "vframe_dmabuf";
	buf = dma_buf_export(&info);
	if (IS_ERR(buf)) {
		err = PTR_ERR(buf);
		goto fail_pages;
	}
	*offset = in_page;
	*size = info.size;
	return buf;

fail_pages:
	drop_pages(pb->pages, pb->npages);
	kvfree(pb->pages);
fail_pb:
	kfree(pb);
fail_count:
	atomic_dec(&exports);
	return ERR_PTR(err);
}

static u32 signal_of(u32 signal_type)
{
	switch ((signal_type >> 8) & 0xff) {
	case 16:
		return VFD_SIGNAL_PQ;
	case 18:
		return VFD_SIGNAL_HLG;
	}
	return VFD_SIGNAL_SDR;
}

static u32 matrix_of(u32 signal_type, u32 height)
{
	switch (signal_type & 0xff) {
	case 9:
	case 10:
		return VFD_MATRIX_BT2020;
	case 1:
		return VFD_MATRIX_BT709;
	case 3:
	case 5:
	case 6:
		return VFD_MATRIX_BT601;
	}
	return height >= 720 ? VFD_MATRIX_BT709 : VFD_MATRIX_BT601;
}

struct pending {
	struct dma_buf *y;
	struct dma_buf *uv;
	int y_fd;
	int uv_fd;
};

/* Fills `a` and holds the two dma-bufs and two reserved descriptors; the caller installs or drops them. */
static int get_frame(struct vfd_get_frame *a, struct pending *p)
{
	u64 deadline = ktime_get_ns() + (u64)a->timeout_ms * NSEC_PER_MSEC;
	struct snap s, again;
	int ret;
	u32 y_bytes, uv_bytes;

	for (;;) {
		ret = take_snap(&s);
		if (!ret && (!a->last_pts || s.pts_us64 != a->last_pts))
			break;
		if (ktime_get_ns() >= deadline)
			return ret ? ret : -ETIMEDOUT;
		usleep_range(1000, 1500);
		if (signal_pending(current))
			return -EINTR;
	}
	ret = check_snap(&s);
	if (ret)
		return ret;

	y_bytes = s.cfg[0].width * (s.height - 1) + s.width;
	uv_bytes = s.cfg[0].width * (s.height / 2 - 1) + s.width;
	a->y_pitch = a->uv_pitch = s.cfg[0].width;
	p->y_fd = get_unused_fd_flags(O_CLOEXEC);
	if (p->y_fd < 0)
		return p->y_fd;
	p->uv_fd = get_unused_fd_flags(O_CLOEXEC);
	if (p->uv_fd < 0) {
		ret = p->uv_fd;
		goto drop_y_fd;
	}
	p->y = export_plane(s.cfg[0].phy_addr, y_bytes, &a->y_offset, &a->y_size);
	if (IS_ERR(p->y)) {
		ret = PTR_ERR(p->y);
		goto drop_fds;
	}
	p->uv = export_plane(s.cfg[1].phy_addr, uv_bytes, &a->uv_offset, &a->uv_size);
	if (IS_ERR(p->uv)) {
		ret = PTR_ERR(p->uv);
		goto drop_y;
	}
	/* the frame must still be the one on the layer now that its pages are held */
	if (take_snap(&again) || !same_frame(&s, &again)) {
		ret = -EAGAIN;
		goto drop_uv;
	}
	a->pts = s.pts_us64;
	a->width = s.width;
	a->height = s.height;
	if ((s.type & VIDTYPE_COMPRESS) && s.comp_width && s.comp_height) {
		a->video_width = s.comp_width;
		a->video_height = s.comp_height;
	} else {
		a->video_width = s.width;
		a->video_height = s.height;
	}
	a->format = (s.type & VIDTYPE_VIU_NV21) ? VFD_FORMAT_NV21 : VFD_FORMAT_NV12;
	a->range = (s.signal_type >> 25) & 1;
	a->matrix = matrix_of(s.signal_type, s.height);
	a->signal = signal_of(s.signal_type);
	a->y_fd = p->y_fd;
	a->uv_fd = p->uv_fd;
	a->y_endian = s.cfg[0].endian;
	a->y_block_mode = s.cfg[0].block_mode;
	a->y_bit_depth = s.cfg[0].bit_depth;
	a->uv_endian = s.cfg[1].endian;
	a->uv_block_mode = s.cfg[1].block_mode;
	a->uv_bit_depth = s.cfg[1].bit_depth;
	return 0;

drop_uv:
	dma_buf_put(p->uv);
drop_y:
	dma_buf_put(p->y);
drop_fds:
	put_unused_fd(p->uv_fd);
drop_y_fd:
	put_unused_fd(p->y_fd);
	return ret;
}

static long vfd_ioctl(struct file *file, unsigned int cmd, unsigned long arg)
{
	struct vfd_get_frame a;
	struct pending p;
	int ret;

	if (cmd != VFD_IOC_GET_FRAME)
		return -ENOTTY;
	if (copy_from_user(&a, (void __user *)arg, sizeof(a)))
		return -EFAULT;
	if (a.size != sizeof(a))
		return -EINVAL;
	a.timeout_ms = min_t(u32, a.timeout_ms, 1000);
	ret = get_frame(&a, &p);
	if (ret)
		return ret;
	if (copy_to_user((void __user *)arg, &a, sizeof(a))) {
		dma_buf_put(p.uv);
		dma_buf_put(p.y);
		put_unused_fd(p.uv_fd);
		put_unused_fd(p.y_fd);
		return -EFAULT;
	}
	/* the descriptors become visible to the caller only now, when nothing can fail any more */
	fd_install(p.y_fd, p.y->file);
	fd_install(p.uv_fd, p.uv->file);
	return 0;
}

static const struct file_operations vfd_fops = {
	.owner = THIS_MODULE,
	.unlocked_ioctl = vfd_ioctl,
	.compat_ioctl = vfd_ioctl,
};

static struct miscdevice vfd_misc = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "vframe_dmabuf",
	.mode = 0600,
	.fops = &vfd_fops,
};

static void *find_symbol(const char *name)
{
	struct kprobe kp = { .symbol_name = name };
	void *addr;

	if (register_kprobe(&kp))
		return NULL;
	addr = kp.addr;
	unregister_kprobe(&kp);
	return addr;
}

static int __init vfd_init(void)
{
	BUILD_BUG_ON(sizeof(struct vfd_get_frame) != 112);
	get_cur_frame = (cur_frame_fn)find_symbol("ext_get_cur_video_frame");
	if (!get_cur_frame) {
		pr_err("vframe_dmabuf: ext_get_cur_video_frame not found\n");
		return -ENOENT;
	}
	peek_frame = (vf_peek_fn)find_symbol("vf_peek");
	if (!peek_frame)
		pr_warn("vframe_dmabuf: vf_peek not found, falling back to displayed frame\n");
	return misc_register(&vfd_misc);
}

static void __exit vfd_exit(void)
{
	misc_deregister(&vfd_misc);
}

module_init(vfd_init);
module_exit(vfd_exit);
MODULE_DESCRIPTION("The planes of the frame on the video layer as dma-bufs");
MODULE_LICENSE("GPL");
