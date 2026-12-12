/* SPDX-License-Identifier: GPL-2.0 WITH Linux-syscall-note */
/*
 * /dev/vframe_dmabuf: the planes of the frame on the video layer as dma-bufs for the GPU.
 */
#ifndef VFRAME_DMABUF_H
#define VFRAME_DMABUF_H

#include <linux/ioctl.h>
#include <linux/types.h>

#define VFD_FORMAT_NV12 1
#define VFD_FORMAT_NV21 2

#define VFD_RANGE_LIMITED 0
#define VFD_RANGE_FULL    1

#define VFD_MATRIX_BT601  0
#define VFD_MATRIX_BT709  1
#define VFD_MATRIX_BT2020 2

#define VFD_SIGNAL_SDR 0
#define VFD_SIGNAL_PQ  1
#define VFD_SIGNAL_HLG 2

/*
 * VFD_IOC_GET_FRAME: waits until a frame other than `last_pts` is on the video layer (at most `timeout_ms`; 0 does
 * not wait), then returns two read-only dma-bufs, one for the luma plane and one for the interleaved chroma plane,
 * and what is needed to sample them. Each plane starts `*_offset` bytes into its dma-buf; line n of the luma plane
 * is at y_offset + n * y_pitch, line n of the chroma plane at uv_offset + n * uv_pitch (height / 2 lines).
 * The caller closes both descriptors. Errors: ENODATA no frame, ETIMEDOUT no new frame in time, EOPNOTSUPP the frame
 * has no readable planes (compressed without a double-write copy, 10-bit, blocked), EAGAIN the frame changed
 * while it was exported, EBUSY too many dma-bufs are held.
 */
struct vfd_get_frame {
	/* in */
	__u32 size;		/* sizeof(struct vfd_get_frame) */
	__u32 timeout_ms;
	__u64 last_pts;		/* pts_us64 of the frame the caller has; 0 returns the current frame */
	/* out */
	__u64 pts;		/* pts_us64 of the frame */
	__u32 width;		/* luma samples per line of the plane */
	__u32 height;		/* lines of the luma plane */
	__u32 video_width;	/* the picture size on the video layer, for the aspect fit */
	__u32 video_height;
	__u32 format;		/* VFD_FORMAT_* */
	__u32 range;		/* VFD_RANGE_* */
	__u32 matrix;		/* VFD_MATRIX_* */
	__u32 signal;		/* VFD_SIGNAL_* */
	__s32 y_fd;
	__u32 y_offset;
	__u32 y_pitch;
	__u32 y_size;		/* bytes the dma-buf covers */
	__s32 uv_fd;
	__u32 uv_offset;
	__u32 uv_pitch;
	__u32 uv_size;
	/*
	 * How the decoder wrote each plane, from canvas0_config. endian is the canvas endian mask: bit 0 swaps the bytes of
	 * every 16 bits, bit 1 the 16-bit halves of every 32 bits, bit 2 the 32-bit halves of every 64 bits (7 reverses the
	 * 8 bytes of every group); the display un-swaps on read, a consumer of the dma-buf has to do the same: byte p of a
	 * line is at p ^ (endian & 7) within its group of 8. block_mode and bit_depth are 0 for every plane that is
	 * exported (blocked and 10-bit planes are refused); they are reported for completeness.
	 */
	__u32 y_endian;
	__u32 y_block_mode;
	__u32 y_bit_depth;
	__u32 uv_endian;
	__u32 uv_block_mode;
	__u32 uv_bit_depth;
};

#define VFD_IOC_MAGIC 'F'
#define VFD_IOC_GET_FRAME _IOWR(VFD_IOC_MAGIC, 1, struct vfd_get_frame)

#endif
