# Reading the video layer of 10-bit HEVC

`/dev/amvideocap0` returns a scrambled picture for HEVC on the S7D box. This directory holds the evidence, a userspace
reader (`crates/vframe-cap`) and a loadable kernel module (`amvideocap_cpu.ko`) that read the frame correctly. Neither
needs a kernel image change or a flash.

## Why `/dev/amvideocap0` fails

The kernel is CoreELEC 22.0-Piers_rc2 (`62b6b20120b06153d5b49fac1f4e95cbd7c0fd50`), 5.15.196:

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

## The two readers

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
