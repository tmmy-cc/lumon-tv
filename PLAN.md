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
- The video formats Kodi plays on this SoC. HEVC, H.264 and MPEG-1/2 in Matroska are done; open are
  VP9, AV1, VC-1, MPEG-4 part 2 (Xvid, DivX), plus the containers around them (MP4, AVI, MPEG-TS,
  Blu-ray folders and ISO), 3D (H.264 MVC) and interlaced material.
- 3D video: side-by-side and top-bottom (the decoder plays the packed frame and the display is told the
  3D format through the HDMI vendor infoframe), and frame-packed Blu-ray 3D (H.264 MVC, `VFORMAT_H264MVC`
  with the base and dependent view).
- A look at the picture on the TV: the measurements so far are layer counters.

## 3. Display mode

Switch the HDMI mode and frame rate to the file's native rate through DRM
(connector property `FRAC_RATE_POLICY`) and `/sys/class/display/mode`, and restore
the desktop mode afterwards.

## 4. Audio

Dolby Digital, Dolby Digital Plus, DTS core and Dolby TrueHD pass through (see
[docs/audio.md](docs/audio.md)). Open:

- DTS-HD MA and DTS:X (the core plays today): the high-bit-rate link and the DTS-HD packing, to be
  checked against a real sample.
- Sound that is not passed through: decoding (AAC, FLAC, PCM, and the formats the receiver or the
  settings refuse), downmix and night mode.
- The receiver delay of Dolby Digital Plus and TrueHD (measured for DTS and Dolby Digital only).

## 5. Jellyfin

Sync, artwork, details, episodes and scores are in place (see [docs/library.md](docs/library.md)).
Open:

- Playback progress and watched state reported to the server.
- A WebSocket client for `LibraryChanged` and `UserDataChanged` alongside the polling sync.
- Movies, TV shows, favourites and search tabs; seasons as a choice on the series page.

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

## 9. Glass inside WebKit

The feasibility is settled in [docs/webkit-glass.md](docs/webkit-glass.md): the patches compile, the SkSL matches the WebGL render.
Open, in this order:

1. Build and try (about 2 days): one full build of the patched `libWPEWebKit` on an aarch64 host with 8 or more cores and 12 GB
   (about 1 to 2 hours the first time, minutes for a change of the patches with a warm ccache), a test page with `backdrop-filter:
   lumon-glass()` on the box, the SkSL against the Skia of the web process (m154), the frame cost of the 1540x940 panel on the Mali G310.
2. The page glass in CSS (about 3 days): `GlassPanel` and the snapshot of dialogs give way to the filter; the shell draws glass only
   over the video until step 4.
3. Packaging (about 1.5 days): `build-rootfs-next.sh` installs the built `libwpewebkit-2.0-1` instead of the Debian one, a pinned
   rebuild when Debian updates `wpewebkit`.
4. The video as the root backdrop of the glass (about 7 days, the risk of the plan): the shell hands the plane descriptors of
   `/dev/vframe_dmabuf` to the web process over a Unix socket; the compositor imports them as 4-byte-texel images, runs `vframe.sksl`
   once per picture into an RGBA8 image and paints it under the backdrop subtree of the glass layers, a `CompositionReason::VideoFrame`
   per picture damages those layers. The alternative of splitting the page into layer buffers for a glass pass in the shell touches the web
   process, the IPC, the WPE Platform API and the shell, and gives up the direct scanout of the page buffer; it is not planned.

Decisions: a patched WebKit to maintain (about 550 added lines in 18 files, conflicts to expect in `SkiaCompositingLayer*` at every
update of Debian's package), a build host, and whether the video glass goes this way or stays with the shell.

## Naming and a system of its own

- Rename the repository and the crates from lumen-player (`lumen-server`, `lumen.service`, the paths under
  `/storage/wpe`) to Lumon TV once the setup on the box is settled.
- A minimal NixOS configuration that the Amlogic box boots from a USB stick: kernel and device tree of the box, the Amlogic
  video and audio drivers, the Mali userspace, libamcodec, `lumon-server` and the UI engine as services, and no Kodi or
  CoreELEC. The boot animation of the UI is the first thing after the kernel.

