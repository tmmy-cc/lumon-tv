// Host test of amvideocap_cpu.h: the block layouts, P010 and the colour matrices.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <stdbool.h>
typedef uint8_t u8; typedef uint16_t u16; typedef int16_t s16; typedef uint32_t u32; typedef uint64_t u64;
#define ALIGN(x, a) (((x) + (a) - 1) & ~((a) - 1))
#define EINVAL 22
#include "../amvideocap_cpu.h"

static int fails;
#define CHECK(c, ...) do { if (!(c)) { printf("FAIL line %d: ", __LINE__); printf(__VA_ARGS__); printf("\n"); fails++; } } while (0)

/* Writes one sample at (x, line) of a plane in the given layout. */
static void put(u8 *base, const struct amcap_plane *p, u32 xb, u32 line, u8 v)
{
	base[amcap_offset(p, xb, line)] = v;
}

static void fill(struct amcap_frame *f, u8 *ybuf, u8 *uvbuf, u32 w, u32 h, bool p010, u32 blk,
		 int (*ysample)(u32, u32), int cb, int cr)
{
	u32 bps = p010 ? 2 : 1, x, y;
	u32 stride = blk ? ALIGN(w * bps, 64) : w * bps + 64;

	f->width = w; f->height = h; f->p010 = p010;
	f->y = (struct amcap_plane){ .base = ybuf, .stride = stride, .height = h, .blk = blk };
	f->uv = (struct amcap_plane){ .base = uvbuf, .stride = stride, .height = h / 2, .blk = blk };
	for (y = 0; y < h; y++)
		for (x = 0; x < w; x++) {
			int v = ysample(x, y);
			if (p010) { put(ybuf, &f->y, x * 2, y, 0); put(ybuf, &f->y, x * 2 + 1, y, v); }
			else put(ybuf, &f->y, x, y, v);
		}
	for (y = 0; y < h / 2; y++)
		for (x = 0; x < w / 2; x++) {
			if (p010) {
				put(uvbuf, &f->uv, x * 4, y, 0); put(uvbuf, &f->uv, x * 4 + 1, y, cb);
				put(uvbuf, &f->uv, x * 4 + 2, y, 0); put(uvbuf, &f->uv, x * 4 + 3, y, cr);
			} else {
				put(uvbuf, &f->uv, x * 2, y, cb); put(uvbuf, &f->uv, x * 2 + 1, y, cr);
			}
		}
}

static int ramp(u32 x, u32 y) { return 16 + ((x / 4 + y / 4) % 220); }
static int flat(u32 x, u32 y) { (void)x; (void)y; return 126; }

int main(void)
{
	const u32 w = 256, h = 128;
	static u8 yb[1 << 20], uvb[1 << 20], ref[64 * 32 * 3], out[64 * 32 * 3];
	struct amcap_frame f;
	u32 blk, p;

	/* the same picture in every layout and bit depth gives the same output */
	memset(&f, 0, sizeof f);
	fill(&f, yb, uvb, w, h, false, 0, ramp, 100, 160);
	CHECK(amcap_convert(&f, ref, 64, 32) == 0, "linear 8-bit");
	for (p = 0; p < 2; p++)
		for (blk = 0; blk < 3; blk++) {
			memset(yb, 0, sizeof yb); memset(uvb, 0, sizeof uvb);
			fill(&f, yb, uvb, w, h, p, blk, ramp, 100, 160);
			memset(out, 0, sizeof out);
			CHECK(amcap_convert(&f, out, 64, 32) == 0, "convert p010=%u blk=%u", p, blk);
			CHECK(memcmp(out, ref, sizeof ref) == 0, "p010=%u blk=%u differs from the linear 8-bit output", p, blk);
		}

	/* mid grey, neutral chroma: all three channels equal and in range */
	memset(&f, 0, sizeof f);
	fill(&f, yb, uvb, w, h, true, 2, flat, 128, 128);
	CHECK(amcap_convert(&f, out, 64, 32) == 0, "grey");
	CHECK(out[0] == out[1] && out[1] == out[2] && abs(out[0] - 130) <= 2, "grey is %u %u %u", out[0], out[1], out[2]);

	/* red: Y 63, Cb 102, Cr 240 in BT.709 limited range */
	memset(&f, 0, sizeof f);
	f.matrix = AMCAP_MATRIX_BT709;
	fill(&f, yb, uvb, w, h, false, 0, flat, 102, 240);
	memset(yb, 63, sizeof yb);
	for (u32 y = 0; y < h; y++) for (u32 x = 0; x < w; x++) put(yb, &f.y, x, y, 63);
	CHECK(amcap_convert(&f, out, 64, 32) == 0, "red");
	CHECK(out[2] > 245 && out[1] < 12 && out[0] < 12, "red is %u %u %u", out[0], out[1], out[2]);

	/* a frame whose stride is shorter than the picture is refused */
	f.y.stride = 8;
	CHECK(amcap_convert(&f, out, 64, 32) == -EINVAL, "short stride");

	/* NV21 swaps the chroma pair */
	memset(&f, 0, sizeof f);
	f.matrix = AMCAP_MATRIX_BT709;
	fill(&f, yb, uvb, w, h, false, 0, flat, 102, 240);
	f.vu = true;
	CHECK(amcap_convert(&f, out, 64, 32) == 0, "nv21");
	CHECK(out[0] > 245 && out[2] < 100 && out[1] < 130, "nv21 swapped is %u %u %u", out[0], out[1], out[2]);

	printf(fails ? "%d failures\n" : "all passed\n", fails);
	return fails != 0;
}
