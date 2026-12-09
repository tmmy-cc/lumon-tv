# Plan

Open work toward replacing Kodi on the box. Status of the existing parts is in
[README.md](README.md).

## 1. UI over the video layer

The output plane carries alpha and blends pre-multiplied, and the player page is transparent
(see the README). What is still open is seeing it over a playing video: that needs the
playback of item 2, and a check that the colours of the UI stay right on top of HDR and
Dolby Vision video (Kodi renders its GUI into a buffer and converts it before compositing).

## 2. Video playback

HEVC without Dolby Vision plays on the hardware layer (see [docs/aml-playback.md](docs/aml-playback.md)).
Open:

- Demux real files with libavformat instead of a pre-cut elementary stream, including
  Annex-B conversion and the delimiters the splitter needs.
- Dolby Vision: `dv_enable`, profile 7 to 8 conversion (the `dolby_vision` crate), the
  `dec_mode` stream path for FEL, and the DRM/sysfs policy properties Kodi sets.
- HDR10 static metadata (the `config` string of `codec_para_t`) and HDR10+ through
  `codec_checkin_hdr10p_data`; without them the TV is not told the picture is HDR.
- Pause, seek, end of stream, the other codecs (H.264, AV1, VP9), and a video clock shared
  with audio instead of the free-running release.
- A look at the picture on the TV: the measurements so far are layer counters.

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
