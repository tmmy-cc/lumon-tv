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

`/sys/kernel/debug/dri/0/state` during a run: the browser's framebuffer is on plane
`osd0`, format `XR24`, `pixel_blend=0`. The planes `osd1` and `video0` are unused. The
page is therefore opaque; see PLAN.md, item 1.

## Measurements

See the table in the README. The reports come from the page itself (`requestAnimationFrame`
intervals posted to `/telemetry` every two seconds); memory is PSS from
`/proc/<pid>/smaps_rollup`, CPU from `top`.

## Files

| File | Purpose |
|------|---------|
| `tools/wpe/build-rootfs.sh` | builds the rootfs in the aarch64 `debian:trixie` container and unpacks it on the box |
| `tools/wpe/run-on-box.sh` | stops Kodi, mounts, starts the server and the browser, prints the report, restores Kodi |
| `tools/wpe/bench.html` | animation benchmark with Lumen's load: sliding cards, crossfade, glass buttons |
| `tools/wpe/collector.py` | serves a directory and logs POSTs to `/telemetry` |
| `tools/wpe/summarize.py` | statistics over the reported windows |
