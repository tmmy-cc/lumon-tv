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
