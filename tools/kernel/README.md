# amvideocap_cpu

A loadable kernel module that gives a picture of the video layer for the frames `/dev/amvideocap0` cannot read:
10-bit HEVC (P010 planes) and decoders that give plane addresses instead of canvas numbers. It needs no kernel image
change and no flash.

## Why `/dev/amvideocap0` fails on HEVC

The kernel is CoreELEC 22.0-Piers_rc2 (`62b6b20120b06153d5b49fac1f4e95cbd7c0fd50`), 5.15.196:

| Part | Source | Commit |
|------|--------|--------|
| kernel | `CoreELEC/linux-amlogic`, branch `5.15.196_20260306` | `072f8e99e0ac66d88d7278784e922e08e8253210` |
| drivers (`amvideocap.c`, video sink) | `CoreELEC/common_drivers` | `41bce58b691ec273db3096099ee0b84ea7578181` |
| decoders | `CoreELEC/media_modules-aml` | `c15aebb1ac93028d0aceadf8f35dda2204d33424` |
| configuration | `projects/Amlogic-ce/devices/Amlogic-no/linux/linux.aarch64.conf` of the CoreELEC tag | |
| compiler | Android clang 17.0.2 (r487747c), `LLVM=1` | |

- The S7D video layer has a linear MIF (`amvideo_s7d.mif_linear = 1` in `video.c`). `canvas_update_for_mif` writes the
  plane addresses and strides into the `VD1_IF0_BADDR_*` and `STRIDE_*` registers. `get_layer_display_canvas(0)` reads
  `VD1_IF0_CANVAS0`, which is not the frame on screen, and `amvideocap` hands that number to GE2D.
- The HEVC decoder in multi-instance mode gives `vf->canvas0Addr = -1` and the planes in `vf->canvas0_config[]`
  (`vh265.c`, `set_canvas`). The frame can be read only from there.
- With `double_write_mode` 0 the frame is AFBC compressed (`VIDTYPE_COMPRESS`), which neither GE2D nor the CPU path
  reads. A linear copy needs `double_write_mode` 1 or `0x10`, or `0x10000` additionally for P010 planes. The module
  parameter applies to a decoder instance only when it starts, and a `hevc_double_write_mode` in the stream
  configuration overrides it.
- GE2D has no 10-bit NV12/NV21 input, so P010 frames need another converter anyway.

## The module

`amvideocap_cpu.ko` registers `/dev/amvideocap_cpu` with the ioctls of `/dev/amvideocap0` (width `V,2`, height `V,3`,
wait in ms `V,5`, capture point `V,6`, source size `V,0x21` and `V,0x22`, state `V,0x31`). A `read` at offset 0
returns width x height x 3 bytes, blue first, converted from the frame on the video layer by `amvideocap_cpu.h`:

- 8-bit and P010 NV12/NV21 planes; linear, 32x32 and 64x32 block layouts
- planes from `canvas0_config[]` when `canvas0Addr == -1`, otherwise from the canvases named in the frame
- BT.601, BT.709 and BT.2020 matrices from `signal_type`, limited or full range; HDR transfer curves are not mapped
- frames with `VIDTYPE_COMPRESS` and 4:2:2 or 4:4:4 layouts give `EOPNOTSUPP`
- with a wait set, a read returns when a frame other than the previous one is on the layer

The frame comes from `ext_get_cur_video_frame`, which the video sink does not export. The module finds its address with
a short-lived kprobe on the symbol (kprobes are enabled in the kernel configuration).

`tools/wpe/video-cap.py out.ppm 480 270 /dev/amvideocap_cpu` reads through it.

## Build

`tools/kernel/build.sh` builds `out/amvideocap_cpu.ko` in an arm64 Debian container (Docker or colima) from the three
pinned source trees. Vermagic is `5.15.196 SMP preempt mod_unload modversions aarch64`. The module imports exported
symbols, so it carries their CRCs; they come from a full kernel build in the same tree, or from
`box/module-crcs.py` (CRCs the running kernel's own modules were built with) passed as the argument.

`test/convert_test.c` is a host test of the converter: `cc -Itest/shim -o /tmp/t test/convert_test.c && /tmp/t`.

## Checks on the box

1. `box/vf-probe.sh [seconds]`, as root with a video on the screen: prints the decoder parameters, the VD1 registers and
   the frames the layer takes (type, `canvas0Addr`, plane addresses, sizes, bit depth). It adds one kprobe event and
   removes it on exit.
2. `box/module-crcs.py <symbols>`: prints the CRC lines of the running kernel for the symbols the module imports.
3. `insmod amvideocap_cpu.ko`, then `video-cap.py out.ppm 480 270 /dev/amvideocap_cpu` during playback.

## Rebuilding the kernel image instead

A patched `amvideocap.c` in the image changes the `amvideocap` object that is built into the kernel; the other modules
(media_modules-aml, wifi) are version-matched to the image, so the rebuilt image must keep every CRC and vermagic.
`/flash/kernel.img` is an Android boot image (kernel `Image.lzo`, zstd initramfs, DTB image as second stage) on the FAT
`/flash` partition; replacing it needs the original aside and a way to restore it from another computer. A frame
conversion in the vsync callback of `ext_frame_capture_poll` runs in interrupt context, so the conversion belongs in
`read()` as in this module. The module gives the same result without that risk.
