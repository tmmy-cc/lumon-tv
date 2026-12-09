# WPE WebKit on the CoreELEC box

How the browser runs on the box's display, and what had to be solved to get there.

## Layout

CoreELEC has no browser and no package manager, so the browser lives in a Debian
trixie root filesystem under `/storage/wpe` (465 MB), entered with `chroot`:

- Packages: `cog` 0.18.4 and `libwpewebkit-2.0-1` 2.48.3 (legacy libwpe and WPEBackend-fdo
  integration, Skia renderer), plus fonts and certificates.
- `dev`, `proc`, `sys` and `run/udev` of the host are bind-mounted into the chroot.
  The web directory is copied to `/storage/wpe/storage/web`.
- Kodi is stopped while the browser runs; it holds the DRM master.
- `lumen-server` (or `tools/wpe/collector.py`) runs on the host and listens on
  `127.0.0.1:8099`; the chroot shares the network namespace.

## GPU stack

The box's EGL, GLESv2 and GBM entry points are all in the Mali blob
(`/usr/lib/libMali.valhall.g310.so`). `build-rootfs.sh` replaces Debian's Mesa and
glvnd libraries with symlinks to a copy of that blob, and copies the box's own
`libwayland-client`, `-server`, `-egl` and `-cursor` into the chroot.

Two settings are needed:

- The web process does its EGL work through Wayland. With Debian's libwayland 0.23 it
  crashed in the compositor thread (`unhandled exception: DABT ... in libwayland-client`);
  with the box's libwayland 0.26, which the Mali blob was built against, it runs.
- `cog --platform=drm` with its default `modeset` renderer fails to import the web process's
  dma-buf into a GBM buffer and then faults. `--platform-params=renderer=gles` imports
  it as an EGL image and paints it with GLES, which works.

The environment of the browser: `WPE_PLATFORM=drm`, `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1`
(no bubblewrap sandbox in the chroot), `WEBKIT_SKIA_ENABLE_CPU_RENDERING=0`.

## Display plane

The browser's framebuffer is on plane `osd0` (the primary plane). Stock `cog` asks EGL for a
config without alpha, which gives `XR24` and an opaque page. `tools/wpe/cog-drm-alpha.patch`
asks for an 8-bit alpha channel; `build-cog-alpha.sh` builds the DRM module from the same
0.18.4 source and installs it in the chroot (the original stays as `libcogplatform-drm.so.orig`).
With it the Mali EGL config selects `AB24` (ABGR8888).

The plane's DRM property is the standard "pixel blend mode" with the values
Pre-multiplied=0, Coverage=1, None=2; `osd0` is at 0, which matches the pre-multiplied output
of WPE, so nothing has to be set. (The kernel's state dump prints it as `pixel_blend`.)
`tools/wpe/drm-props.py` lists the properties. `osd1` is at 1 (Coverage) and unused.

## Measurements

See the table in the README. The reports come from the page itself (`requestAnimationFrame`
intervals posted to `/telemetry` every two seconds); memory is PSS from
`/proc/<pid>/smaps_rollup`, CPU from `top`.

## Files

| File | Purpose |
|------|---------|
| `tools/wpe/build-cog-alpha.sh`, `cog-drm-alpha.patch` | build and install cog's DRM module with an alpha-capable output |
| `tools/wpe/drm-props.py` | lists the DRM properties of the planes through libdrm |
| `tools/wpe/build-rootfs.sh` | builds the rootfs in the aarch64 `debian:trixie` container and unpacks it on the box |
| `tools/wpe/run-on-box.sh` | stops Kodi, mounts, starts the server and the browser, prints the report, restores Kodi |
| `tools/wpe/bench.html` | animation benchmark with Lumen's load: sliding cards, crossfade, glass buttons |
| `tools/wpe/collector.py` | serves a directory and logs POSTs to `/telemetry` |
| `tools/wpe/summarize.py` | statistics over the reported windows |

## Rendering defects with GPU rasterisation

With `WEBKIT_SKIA_ENABLE_CPU_RENDERING=0` (Skia rasterising tiles on the Mali GPU) the frames that WPE exports are incomplete: whole 512x512 tiles are missing, and untouched areas hold uninitialised memory (coloured 16x16 blocks). On the transparent player screen the parts that do repaint (the time labels, the state label, the badges, "Ends at") show as black boxes while the rest of the scrim is transparent. One painting thread (`WEBKIT_SKIA_GPU_PAINTING_THREADS=1`), disabling damage propagation (`--features=-PropagateDamagingInformation,-UnifyDamagedRegions`) and a continuously animated full-screen layer did not change this.

`tools/wpe/fb-dump.py` (on the box) and `tools/wpe/fb2png.py` (on the host) write the scanned-out buffer of the OSD plane as PNG, composited over gray, which is how the defect was found. With CPU rasterisation the buffer is complete at 1080p and at 2160p during playback. The cost is frame rate: the scripted demo averaged 45-46 fps with CPU rasterisation against 53 with GPU rasterisation.

## Frame time per step

`?demo=1&telemetry=1` tags the frames of each scripted key press (800 ms) and reports the mean and worst frame time per step; `tools/wpe/summarize.py` prints them next to the frame-rate summary. With CPU rasterisation the profile was (scripted demo, 45 s, 1080p60):

| Change | mean fps | windows >= 55 fps | windows < 45 fps |
|---|---|---|---|
| start | 45.5 | 5% | 45% |
| no backdrop (experiment) | 55.6 | 60% | 0% |
| backdrop images as layers (`will-change: opacity`), detail dimming as an overlay instead of `filter: brightness` | 51.9 | 50% | 23% |
| backdrop fade 300 ms instead of 600 ms | 53.8 | 50% | 9% |

The backdrop crossfade is the largest cost: the cost follows the number of frames in which two full-screen layers blend, not the image size (pre-scaled 1920x1080 images changed nothing) and not the overlap order (fading the new image over an opaque old one changed nothing). The hero logo's `drop-shadow` filter costs about 2.6 fps, which is rasterised again at every focus change. Without any backdrop fade the demo averages 55.4 fps.

## Colour check over HDR video

`POST /api/note` (body = text, empty clears it) makes the player screen show the text large in rainbow colours with a strip of pure sRGB swatches under it; `GET /api/player` returns it as `note`. With it, VPP settings can be changed live while the picture is judged on the TV (`tools/wpe/session.sh` with a background loop that writes `/sys/module/aml_media/parameters/*` and posts a note per step; busybox `wget` does not talk to the server, use `curl`).

Result on the box with the HDR10 file at 2160p24: the overlay colours look right with the stock settings (`gamut_conv_enable=0`, `sdr_saturation_offset=20`, `hdr_policy=1`, `sdr_ref_mode=0`). Changing `gamut_conv_enable`, `sdr_saturation_offset` or `sdr_ref_mode` made no visible difference; `hdr_policy=2` did not change `hdmi_hdr_status` while the video played. The plane format `AB24` is DRM ABGR8888 (bytes R, G, B, A), which `fb2png.py` decodes by default.
