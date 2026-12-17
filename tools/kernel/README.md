# The frame of the video layer

`/dev/amvideocap0` returns a scrambled picture for HEVC on the S7D box. This directory holds the evidence for that, two
readers that copy the frame into user space (`crates/vframe-cap` and `amvideocap_cpu.ko`; both are debugging and
fallback tools), and `vframe_dmabuf.ko`, which hands the planes of the frame to the GPU without a copy. None of them
needs a kernel image change or a flash.

- [vframe_dmabuf: the planes as dma-bufs for the GPU](#vframe_dmabuf)
- [Why `/dev/amvideocap0` fails](#why-devamvideocap0-fails)
- [The two readers that copy](#the-two-readers)

## vframe_dmabuf

`vframe_dmabuf.ko` creates `/dev/vframe_dmabuf` (mode 0600). An ioctl returns two read-only dma-bufs over the 8-bit
planes the decoder wrote for the frame on the video layer, the luma plane and the interleaved chroma plane, with what a
shader needs: no pixel passes through the CPU. With `double_write_mode` 3 (set before the playback starts) every HEVC
frame has such an uncompressed quarter-size copy; the display keeps the 10-bit AFBC picture.

```c
#include "tools/kernel/dmabuf/vframe_dmabuf.h"
struct vfd_get_frame a = { .size = sizeof a, .timeout_ms = 100, .last_pts = last };
ioctl(fd, VFD_IOC_GET_FRAME, &a);   /* _IOWR('F', 1, struct vfd_get_frame), 112 bytes */
```

| Field | Meaning |
|-------|---------|
| in `size`, `timeout_ms`, `last_pts` | `sizeof` of the struct; how long to wait (at most 1000 ms; 0 does not wait); the `pts` of the frame the caller has, so that the call returns the next one (0 returns the current frame) |
| out `pts` | `pts_us64` of the frame |
| out `width`, `height` | size of the plane in luma samples (960x540 for a 4K film with `double_write_mode` 3) |
| out `video_width`, `video_height` | the picture size on the video layer (3840x2160), for the aspect fit |
| out `format` | `VFD_FORMAT_NV12` or `VFD_FORMAT_NV21` (the order of the chroma pair) |
| out `range`, `matrix`, `signal` | `VFD_RANGE_*` limited or full; `VFD_MATRIX_*` BT.601, BT.709, BT.2020; `VFD_SIGNAL_*` SDR, PQ, HLG |
| out `y_fd`, `y_offset`, `y_pitch`, `y_size` | luma dma-buf; line n starts at `y_offset + n * y_pitch`; bytes the dma-buf covers |
| out `uv_fd`, `uv_offset`, `uv_pitch`, `uv_size` | the same for the chroma plane, `height / 2` lines of `width` bytes |
| out `y_endian`, `y_block_mode`, `y_bit_depth`, `uv_*` | the canvas fields the decoder wrote the plane with. `endian` 7 (HEVC double write) means the 8 bytes of every group are reversed in memory: byte p of a line is at `p ^ (endian & 7)`; a consumer un-swaps like the display does. `block_mode` and `bit_depth` are 0 for every exported plane |

- **Waiting for the next frame.** A thread that blocks in the ioctl with `last_pts` set and a timeout of 100 ms wakes up
  within about 2 ms of a new frame. The device has no `poll`.
- **No frame.** `ENODATA` when nothing is on the video layer, `ETIMEDOUT` when no new frame came in time. `EOPNOTSUPP`
  when the frame has no readable planes (compressed without a double-write copy, 10-bit, blocked layout, 4:2:2,
  larger than 1920x1088); the page then does without the video behind the glass. `EAGAIN` when the frame changed while
  its pages were taken: ask again. `EBUSY` when 16 dma-bufs are already held.
- **File descriptors.** Both are close-on-exec and belong to the caller, who closes them after `eglCreateImage` (the
  image keeps its own reference) or after the frame is drawn. The two descriptors of a frame are independent dma-bufs.
- **Importing.** The R8 and GR88 plane images are rejected by the Mali driver (`EGL_BAD_PARAMETER`). Each plane is
  imported as `DRM_FORMAT_ABGR8888` (4 bytes per texel, `ceil(width/4)` texels by `height` rows for luma, `height/2`
  for chroma, pitch as reported); the import accepts only the first variant of ABGR, ABGR with an explicit linear
  modifier, ARGB, ARGB with modifier that the driver takes. `crates/vframe-gl` does this and the decode pass below.
  The one-image `DRM_FORMAT_NV12` import with `samplerExternalOES` works but does not un-swap, which shows 8-pixel banding.
- **Decode pass (`crates/vframe-gl`).** A fragment shader over a `width` x `height` RGBA8 framebuffer texture: for pixel
  x it takes byte `x ^ endian` of its group of 8 from the RGBA texel (component select), the same for the chroma
  pair, expands the range, applies the matrix as in `ui/src/shaders/glass.frag` `video_rgb()` and writes R'G'B'. PQ is
  not tone mapped; `Decoded::signal` tells the glass pass. API, with the EGL context current:
  `Gl::load()`, `Decoder::new(&gl)`, `Device::open()`, `device.get(last_pts, timeout_ms)` returning a `Frame` that owns
  the descriptors, `decoder.decode(&gl, display, &frame)` returning `Decoded { texture, width, height, pts,
  video_width, video_height, signal }`; the texture belongs to the decoder, is `GL_TEXTURE_2D` with LINEAR
  filtering, row 0 is the top line. `decode` ends with `glFinish`, so the frame can be dropped (descriptors closed)
  right after. GL state it touches is saved and restored.
- **Lifetime.** Each dma-buf holds a reference on every page of its plane. The decoder may free or reuse the buffer
  while the GPU still maps it; the pages then stay allocated (they are not given to anyone else) and the GPU reads
  whatever the decoder or its successor wrote there, at worst a torn picture. Only pages that no one else uses are
  accepted: a page that is mapped, anonymous, in the page cache, on an LRU list or a slab object makes the ioctl fail,
  and the check runs after the references are taken and again after the frame is confirmed as still on the layer.
  The module cannot be removed while a dma-buf exists (`rmmod` fails with "in use"). A client that holds a frame
  after the playback ended keeps the pages of a freed decoder buffer pinned until it closes the descriptors; the next
  decoder start can then fail to get that memory, so a client closes its frames within a frame or two.
- **Cache.** The decoder writes through its own DMA and the CPU never touches the planes, so the mapping for the GPU
  skips cache maintenance (`DMA_ATTR_SKIP_CPU_SYNC`).
- **Read only.** The dma-bufs are exported read-only, but the GPU's import decides what it maps; a client only
  samples them.

`crates/vframe-gl-test` (`vframe-gl-test`) is the test client: `probe` prints the EGL and GL strings and the extensions
that matter, `fake` renders synthetic planes through the shader, `udmabuf` does the same through real dma-bufs made
with `/dev/udmabuf`, `grab` runs the decode pass on the frame of the video layer (or `--mode external` for the driver's own NV12 conversion) and writes it as a PPM (`--endian N`, `--swap-uv` override the reported values) (the only place where pixels are
read back), and `soak` imports and renders every new frame and reports the time per import, the frame rate, the CPU
time and the memory. `--platform default|surfaceless|gbm:/dev/dri/renderD128`
the EGL platform.

### Load, use, unload

```
insmod /storage/vframe_dmabuf.ko        # silent on success: ls -l /dev/vframe_dmabuf
...                                     # a client calls VFD_IOC_GET_FRAME
rmmod vframe_dmabuf                     # fails while a dma-buf of the module exists; close the clients first
```

The module stays loaded until `rmmod` or a reboot; nothing is written to `/flash` or `/storage` by it. A refused load
names the symbol whose CRC disagrees ("disagrees about version of symbol") and changes nothing. If the kernel logs an
oops, `reboot` clears everything. The CRCs of 18 of the 33 imported symbols are confirmed against the box; the others
come from the offline build of the same sources.

## Why `/dev/amvideocap0` fails

The kernel of this investigation was CoreELEC 22.0-Piers_rc2 (`62b6b20120b06153d5b49fac1f4e95cbd7c0fd50`), 5.15.196:

| Part | Source | Commit |
|------|--------|--------|
| kernel | `CoreELEC/linux-amlogic`, branch `5.15.196_20260306` | `072f8e99e0ac66d88d7278784e922e08e8253210` |
| drivers (`amvideocap.c`, video sink) | `CoreELEC/common_drivers` | `41bce58b691ec273db3096099ee0b84ea7578181` |
| decoders | `CoreELEC/media_modules-aml` | `c15aebb1ac93028d0aceadf8f35dda2204d33424` |
| configuration | `projects/Amlogic-ce/devices/Amlogic-no/linux/linux.aarch64.conf` of the CoreELEC tag | |
| compiler | Android clang 17.0.2 (r487747c); the tree builds with Debian clang 19 and gives the same exported-symbol CRCs | |

A full build of these sources in an arm64 container takes 28 minutes on 4 CPUs. Its Module.symvers matches the CRCs of
30 symbols read from the running kernel's modules.

Measured on the box with `vf-probe.sh` (Mortal Engines, HEVC 4K 10-bit, 24 fps, `amvdec_h265`):

| `double_write_mode` | Frame the video layer holds | Readable |
|--------------------|------------------------------|----------|
| 0 | `type` 0x501000 (AFBC compressed), no planes | no |
| 0x10 | 8-bit NV21, 3840x2160, `canvas0Addr` -1, planes in `canvas0_config` | yes, but the display is 8-bit |
| 3 | AFBC picture on the display plus an uncompressed 8-bit NV21 copy at 960x540 in `canvas0_config` | yes |

The decoder parameter applies when a decoder instance starts. The plane addresses lie in the `reserved` ranges of
`/proc/iomem`, and the chroma plane follows the luma plane directly.

`/dev/amvideocap0` fails because the S7D video layer has a linear MIF (`amvideo_s7d.mif_linear = 1` in `video.c`): the
plane addresses go to the `VD1_IF0_BADDR_*` registers and `get_layer_display_canvas(0)` returns `VD1_IF0_CANVAS0`, which
names other canvases (the capture read 0x58/0x59, the layer used 0x5e/0x5f). The HEVC decoder gives `canvas0Addr = -1`
and the planes only in `canvas0_config[]`. GE2D also has no 10-bit input.

## The two readers that copy

Both readers copy the planes into user space; the GPU path above does not.

Both read the frame on the layer from the `vframe_s` in `cur_dispbuf[0]` and convert the linear planes on the CPU with
the same algorithm: 8-bit and P010 NV12/NV21, linear, 32x32 and 64x32 layouts, BT.601/709/2020 and limited or full
range from `signal_type`. HDR transfer curves are not mapped. Frames without planes (compressed, `double_write_mode` 0)
and 4:2:2 or 4:4:4 frames are refused.

| | `vframe-cap` (userspace) | `amvideocap_cpu.ko` (module) |
|---|---|---|
| Frame address | `cur_dispbuf` from `/proc/kallsyms`, read through `/proc/kcore` | `ext_get_cur_video_frame`, found through a short-lived kprobe |
| Plane access | `/dev/mem` (`pread`, or a mapping with byte loads when the kernel does not map the range) | linear mapping or `ioremap_wc` |
| Needs | root; `CONFIG_PROC_KCORE`, `DEVMEM` without `STRICT_DEVMEM`, `KALLSYMS_ALL` (all set) | `insmod` of a file whose vermagic and symbol CRCs match |
| Failure | an error message | a faulty module can oops the kernel and force a reboot |
| Capture loop | none; reads the current frame at any time | none |
| Stock ioctls | no | yes (`/dev/amvideocap_cpu`, usable by `video-cap.py`) |
| Tied to the kernel build | offsets of `vframe_s`; checked by the frame size sanity test | the build |
| Cache | planes are read through the kernel's own mapping; a stale line can show part of an earlier frame | stale lines are dropped for mapped memory; unmapped memory is read uncached |

`vframe-cap` is the recommended reader: it cannot take the kernel down. The module is the fallback if `/proc/kcore` or
`/dev/mem` are not usable from the consumer.

`vframe-cap OUT.ppm [WIDTH HEIGHT]` (default 480x270) prints the source size, the presentation time, the frame type and
the plane addresses. For a compressed frame without planes it names the cause.

## The module

`amvideocap_cpu.ko` registers `/dev/amvideocap_cpu` with the ioctls of `/dev/amvideocap0` (width `V,2`, height `V,3`,
wait in ms `V,5`, capture point `V,6`, source size `V,0x21` and `V,0x22`, state `V,0x31`). A `read` at offset 0 returns
width x height x 3 bytes, blue first. With a wait set, a read returns when a frame other than the previous one is on the
layer. `tools/wpe/video-cap.py out.ppm 480 270 /dev/amvideocap_cpu` reads through it.

`build.sh` builds `out/amvideocap_cpu.ko` in an arm64 container from the pinned sources (vermagic
`5.15.196 SMP preempt mod_unload modversions aarch64`). The module imports 33 exported symbols; the CRCs of 30 are
confirmed against the box, `__ioremap`, `iounmap` and `arm64_use_ng_mappings` come from the offline build.

```
insmod /storage/amvideocap_cpu.ko        # dmesg shows nothing on success; ls -l /dev/amvideocap_cpu
rmmod amvideocap_cpu                     # while no process has the device open
```

A refused load names the symbol whose CRC disagrees ("disagrees about version of symbol") and changes nothing.

## Checks on the box

1. `box/vf-probe.sh [seconds]`, as root with a video on the screen: decoder parameters, `VD1_IF0_CANVAS0`, the frames the
   capture driver sees. It adds one kprobe event, runs `/storage/video-cap.py` in a loop meanwhile and removes both on
   exit.
2. `box/module-crcs.py <symbols>`: the CRCs of the running kernel for the given symbols.
3. `vframe-cap`, see above.
4. The module, see above.

`test/convert_test.c` is a host test of the module's converter: `cc -Itest/shim -o /tmp/t test/convert_test.c && /tmp/t`.
`cargo test -p vframe-cap` tests the reader's converter and parsing.

## Rebuilding the kernel image

A patched `amvideocap.c` changes an object that is built into the image; the other modules are version-matched to it.
`/flash/kernel.img` is an Android boot image (kernel `Image.lzo`, zstd initramfs, DTB image) on the FAT `/flash`
partition. The box has no serial or recovery access, so a faulty image is not recoverable from the box. The capture
callback runs in interrupt context in the vsync handler, so a conversion there is unsuitable; it belongs in `read()`.
Both readers above give the result without a flash.
