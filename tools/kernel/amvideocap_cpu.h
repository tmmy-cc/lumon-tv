/* SPDX-License-Identifier: GPL-2.0 */
/*
 * Converts the planes of a decoded frame to a small RGB picture on the CPU.
 *
 * Reads an 8-bit or P010 (10-bit in the upper bits of 16-bit words) NV12/NV21
 * frame from the address that the decoder wrote into, in linear, 32x32 or
 * 64x32 block layout, and writes packed 24-bit pixels, blue first like /dev/amvideocap0, at the requested size by taking
 * the nearest source sample for every output pixel.
 */
#ifndef AMVIDEOCAP_CPU_H
#define AMVIDEOCAP_CPU_H

#include <linux/types.h>

#define AMCAP_MATRIX_BT601  0
#define AMCAP_MATRIX_BT709  1
#define AMCAP_MATRIX_BT2020 2

#define AMCAP_BLK_LINEAR 0
#define AMCAP_BLK_32X32  1
#define AMCAP_BLK_64X32  2

struct amcap_plane {
	const u8 *base;
	u32 stride;	/* bytes per line, or per block row for the blocked layouts */
	u32 height;	/* lines */
	u32 blk;	/* AMCAP_BLK_* */
};

struct amcap_frame {
	struct amcap_plane y;
	struct amcap_plane uv;
	u32 width;
	u32 height;
	bool p010;
	bool vu;	/* chroma pairs are V then U */
	bool full_range;
	u32 matrix;	/* AMCAP_MATRIX_* */
};

/* { y scale, r from cr, g from cb, g from cr, b from cb } in 1/256 */
static const s16 amcap_limited[3][5] = {
	{ 298, 409, 100, 208, 516 },
	{ 298, 459, 55, 136, 541 },
	{ 298, 430, 48, 167, 548 },
};

static const s16 amcap_full[3][5] = {
	{ 256, 359, 88, 183, 454 },
	{ 256, 403, 48, 120, 475 },
	{ 256, 378, 42, 146, 482 },
};

static inline size_t amcap_offset(const struct amcap_plane *p, u32 x_byte, u32 line)
{
	u32 bw, per_row;

	switch (p->blk) {
	case AMCAP_BLK_32X32:
		bw = 32;
		break;
	case AMCAP_BLK_64X32:
		bw = 64;
		break;
	default:
		return (size_t)line * p->stride + x_byte;
	}
	per_row = p->stride / bw;
	return ((size_t)(line / 32) * per_row + x_byte / bw) * (bw * 32) +
	       (line % 32) * bw + x_byte % bw;
}

static inline int amcap_clamp8(int v)
{
	return v < 0 ? 0 : v > 255 ? 255 : v;
}

/* The size in bytes the planes of the frame take, the end of the chroma plane. */
static inline size_t amcap_plane_bytes(const struct amcap_plane *p)
{
	u32 lines = p->blk ? ALIGN(p->height, 32) : p->height;

	return (size_t)lines * p->stride;
}

/* Returns 0 or -EINVAL when the frame cannot be sampled. */
static inline int amcap_convert(const struct amcap_frame *f, u8 *dst, u32 dw, u32 dh)
{
	const u32 bps = f->p010 ? 2 : 1;
	const s16 *k;
	u32 ox, oy;

	if (!f->width || !f->height || !dw || !dh || !f->y.base || !f->uv.base)
		return -EINVAL;
	if (f->width * bps > f->y.stride || f->y.height < f->height ||
	    f->uv.height < f->height / 2)
		return -EINVAL;

	if (f->matrix > AMCAP_MATRIX_BT2020)
		return -EINVAL;
	k = f->full_range ? amcap_full[f->matrix] : amcap_limited[f->matrix];

	for (oy = 0; oy < dh; oy++) {
		u32 sy = (u32)(((u64)(2 * oy + 1) * f->height) / (2 * dh));

		for (ox = 0; ox < dw; ox++) {
			u32 sx = (u32)(((u64)(2 * ox + 1) * f->width) / (2 * dw));
			u32 cx = (sx / 2) * 2 * bps;
			const u8 *yp = f->y.base + amcap_offset(&f->y, sx * bps, sy);
			const u8 *cp = f->uv.base + amcap_offset(&f->uv, cx, sy / 2);
			int y, cb, cr, yy, r, g, b;

			if (f->p010) {
				y = yp[1];
				cb = cp[1];
				cr = cp[3];
			} else {
				y = yp[0];
				cb = cp[0];
				cr = cp[1];
			}
			if (f->vu) {
				int t = cb;

				cb = cr;
				cr = t;
			}
			cb -= 128;
			cr -= 128;
			yy = (f->full_range ? y : y - 16) * k[0];
			r = (yy + k[1] * cr + 128) >> 8;
			g = (yy - k[2] * cb - k[3] * cr + 128) >> 8;
			b = (yy + k[4] * cb + 128) >> 8;
			dst[0] = amcap_clamp8(b);
			dst[1] = amcap_clamp8(g);
			dst[2] = amcap_clamp8(r);
			dst += 3;
		}
	}
	return 0;
}

#endif /* AMVIDEOCAP_CPU_H */
