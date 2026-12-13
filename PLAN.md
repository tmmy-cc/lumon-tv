# Plan

Open work toward replacing Kodi on the box. Status of the existing parts is in
[README.md](README.md). Rules, box procedure and the current state of the glass and WebKit work
are in [docs/handover.md](docs/handover.md).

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
  `dec_mode` stream path for FEL, profile 7 FEL seeking, and the DRM/sysfs policy properties Kodi sets.
- HDR10 static metadata (the `config` string of `codec_para_t`) and HDR10+ through
  `codec_checkin_hdr10p_data`; without them the TV is not told the picture is HDR.
- All video formats and container decoders Kodi supports on this SoC. HEVC, H.264 and MPEG-1/2 in Matroska are done;
  open are VP9, AV1, VC-1, MPEG-4 part 2 (Xvid, DivX), plus every container Kodi demuxes (MP4/MOV, AVI, MPEG-TS/PS,
  FLV, WebM, Ogg, ASF/WMV, Blu-ray folders and ISO, DVD/VOB), 3D (H.264 MVC) and interlaced material.
- 3D video: side-by-side and top-bottom (the decoder plays the packed frame and the display is told the
  3D format through the HDMI vendor infoframe), and frame-packed Blu-ray 3D (H.264 MVC, `VFORMAT_H264MVC`
  with the base and dependent view).
- Picture subtitles: decode and render bitmap subtitle tracks (Blu-ray `S_HDMV/PGS`, DVD `S_VOBSUB`,
  DVB subtitles), including forced tracks, positioned and scaled over the video layer.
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

- Full two-way Jellyfin sync of playback positions, watched/unwatched markings and last-played timestamps
  (reporting playback start/progress/stop and manual watched toggles to the server, and pulling remote
  changes from other Jellyfin clients) so "Continue Watching" / played recently and watched badges stay
  in sync across all clients.
- A WebSocket client for `LibraryChanged` and `UserDataChanged` alongside periodic user-data sync
  (beyond `MinDateLastSaved`, which only tracks metadata saves) so updates made in other clients appear
  without waiting for a full library refresh.
- Movies, TV shows, favourites and search tabs; seasons as a choice on the series page.

## 6. Fluency

The scripted demo shows dips to 40 fps in the heaviest transitions. Candidates:
fewer simultaneous layers during page changes, pre-decoded backdrops, icon sprites
instead of CSS masks, trimming the DOM of off-screen cards.

## 7. Packaging

A systemd unit that starts `lumon-server` and the browser at boot instead of Kodi,
a smaller root filesystem (465 MB today), and a one-command switch back to Kodi.
The browser's web process exited once at start-up in one of seven runs of the UI; the
runner should restart it.

## 8. Input

The browser reads input devices through libinput. Arrow keys on a keyboard drive the UI
in the browser on the Mac; the box's Bluetooth remote and the Switch controller have not
been tried against it.

## 9. Glass inside WebKit

The patched WebKit is built by Nix (`packages.aarch64-linux.wpewebkit-glass`) and runs from a Nix closure that carries its own glibc and
libraries and takes only the kernel and the Mali blob from the box; the same closure becomes the service of the NixOS image of the
section below. The details are in [docs/webkit-glass.md](docs/webkit-glass.md): the patches compile into a working library, and the
headless smoke test draws the glass like the Skia harness. Open, in this order:

1. The test on the box (about 1 day): `tools/webkit/nix-on-box-smoke.sh` runs the closure in a throw-away directory with the glass
   test page and captures the display plane (it stops `lumon.service` for a minute). Then the frame cost of the 1540x940 panel on the
   Mali G310 and the SkSL against the Skia of the web process (m154).
2. The page glass in CSS is done behind `?cssglass=1` for the tab, the pills and the dialogs (see docs/webkit-glass.md for the measurements:
   dialogs open in 100 ms instead of 255, fewer missed refreshes, less memory; a 1540x940 glass costs about 19 ms on the frames in which its
   backdrop changes). Open: the choice of the default (the page switches to the CSS glass when the closure is the player), a cheaper large
   panel (the frost rings and the geometry are 10 of the 19 ms), the player's glass with variant A.
3. The closure as the player (about 1.5 days): `supervise.sh` starts `lumon-shell` from the closure in place of the Debian root filesystem
   `/storage/wpe-next`, the Mali blob comes from the box into the closure's package (`tools/nix/linux-builder.sh add-file`), fonts and
   the types of files are in the closure. A pinned rebuild when nixpkgs updates WebKit.
4. The video as the root backdrop of the glass (about 7 days, the risk of the plan): the shell hands the plane descriptors of
   `/dev/vframe_dmabuf` to the web process over a Unix socket; the compositor imports them as 4-byte-texel images, runs `vframe.sksl`
   once per picture into an RGBA8 image and paints it under the backdrop subtree of the glass layers, a `CompositionReason::VideoFrame`
   per picture damages those layers. Splitting the page into layer buffers for a glass pass in the shell touches the web process, the
   IPC, the WPE Platform API and the shell, and gives up the direct scanout of the page buffer; it is not planned.

Decisions: a patched WebKit to maintain (about 460 added lines in 18 files; `SkiaCompositingLayer*` is new code that changes with
every release, so expect conflicts at each update of nixpkgs' WebKit), and whether the video glass goes this way or stays with the shell.
Main risk of the NixOS image: the Mali blob (r44p0 for the vendor 5.15 kernel with `mali_kbase`) has to stay a package of its own that
provides EGL, GLESv2 and GBM, with libwayland 0.26.

## Naming and a system of its own

- A minimal NixOS image that can be flashed onto a USB stick and booted directly on the Amlogic box:
  kernel and device trees supplied by CoreELEC, the Amlogic video and audio drivers, the Mali userspace,
  libamcodec, `lumon-server` and the UI engine as services, with no Kodi or CoreELEC. The boot animation
  of the UI is the first thing after the kernel.

