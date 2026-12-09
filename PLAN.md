# Plan

Open work toward replacing Kodi on the box. Status of the existing parts is in
[README.md](README.md).

## 1. UI over the video layer

The browser draws on DRM plane `osd0` in format `XR24`, which has no alpha channel,
so the page is opaque. Playback needs `AR24` and the plane property `pixel_blend`
(Kodi sets it too).

- `cog`'s GLES renderer asks EGL for a config with `EGL_ALPHA_SIZE, 0`
  (`platform/drm/cog-drm-gles-renderer.c`, line 211); an alpha size of 8 selects
  an `ARGB8888` config that `osd0` accepts.
- `pixel_blend` has to be set on the plane in the atomic commit.
- Either patch `cog` (small, built in the aarch64 container) or write a launcher in
  Rust on libwpe and WPEBackend-fdo.

## 2. Video playback

Kodi plays through the vendor library `libamcodec` and the hardware video plane;
Dolby Vision is handled by the kernel. Details and the source references are in
`~/Development/docker/docs/media-player-app.md`.

- Rust FFI for `libamcodec` (`codec_para_t`, `codec_write`, `codec_checkin_hdr10p_data`).
- Demux with libavformat, Annex-B conversion, Dolby Vision profile 7 to 8 conversion
  (the `dolby_vision` crate), HDR10+ metadata, PTS and `tsync`.
- First milestone: one Dolby Vision file on the hardware plane with the UI on top.

## 3. Display mode

Switch the HDMI mode and frame rate to the file's native rate through DRM
(connector property `FRAC_RATE_POLICY`) and `/sys/class/display/mode`, and restore
the desktop mode afterwards.

## 4. Audio passthrough

ALSA device `hdmi:CARD=AMLAUGESOUND` with the Amlogic mixer controls Kodi sets per
codec; IEC 61937 packing for E-AC-3 (Atmos), DTS-HD (DTS:X) and TrueHD through
libavformat's spdif muxer.

## 5. Jellyfin

- Playback progress and watched state reported to the server.
- A WebSocket client for `LibraryChanged` and `UserDataChanged` alongside the polling sync.
- Detail data from the server: seasons, episodes, cast, audio and subtitle tracks
  (the UI uses fixtures for these).

## 6. Fluency

The scripted demo shows dips to 40 fps in the heaviest transitions. Candidates:
fewer simultaneous layers during page changes, pre-decoded backdrops, icon sprites
instead of CSS masks, trimming the DOM of off-screen cards.

## 7. Packaging

A systemd unit that starts `lumen-server` and the browser at boot instead of Kodi,
a smaller root filesystem (465 MB today), and a one-command switch back to Kodi.
The browser's web process exited once at start-up in one of seven runs of the UI; the
runner should restart it.

## 8. Input

The browser reads input devices through libinput. Arrow keys on a keyboard drive the UI
in the browser on the Mac; the box's Bluetooth remote and the Switch controller have not
been tried against it.
