# Hardware video playback on the box

How `crates/aml` plays video on the Amlogic hardware decoder and video layer, and what has
been measured.

## Pieces

- `libamcodec.so` is a proprietary prebuilt library. CoreELEC ships it in the package
  `libamcodec` (a tarball from `sources.coreelec.org`, SHA-256 `53134b39...`) together with
  its headers; the library on the box (`/usr/lib/libamcodec.so.0.0`) is the same file
  (SHA-256 `16addd9f...`). `tools/gen-aml-bindings.sh` downloads the package, checks it and
  generates `crates/aml/src/bindings.rs` with bindgen; the headers stay in `~/.cache`.
  The bindings load the library with dlopen, so nothing links against it.
- The decoder is opened as in Kodi (`CAMLCodec::OpenDecoder`) for HEVC without Dolby Vision:
  `stream_type` ES video, `video_type` `VFORMAT_HEVC`, `am_sysinfo.format` 15
  (`VIDEO_DEC_FORMAT_HEVC`), `rate` 96000/fps, `param` `EXTERNAL_PTS`, `dec_mode` frame,
  `video_path` `FRAME_BASE_PATH_AMLVIDEO_AMVIDEO`; then `codec_init`, `codec_pause`,
  `codec_set_cntl_mode(0)`, a 1000 ms delay limit, the 30 s sync threshold,
  `/sys/class/tsync/enable` 0 and `/sys/class/video/freerun_mode` 1.
- H.264 and MPEG-1/2 use the same sequence with the vendor format Kodi picks for them:
  `VFORMAT_H264` with `VIDEO_DEC_FORMAT_H264` (4), above 1920x1088 `VFORMAT_H264_4K2K` with
  entry 14, and `VFORMAT_MPEG12` with entry 0 and no external timestamps. For H.264
  `/sys/module/amvdec_h264/parameters/dec_control` is set to 4 (no fast POC), as Kodi does.
  The demuxer writes H.264 as Annex-B with the `avcC` parameter sets in front of each keyframe
  and passes MPEG-1/2 on as stored.
- Access units are written with `codec_checkin_pts_us64` and `codec_write`. The stream is
  split at access unit delimiters (`hevc_metadata=aud=insert`).

## The frame queue

With the frame-based AMVIDEO path the decoder does not show frames by itself. Decoded frames
are handed to the V4L2 device `/dev/video10`:

- `VIDIOC_DQBUF` (type `VIDEO_CAPTURE`, no buffer setup) returns the next frame: its index and
  its presentation time, packed as `tv_sec << 32 | tv_usec` in microseconds.
- `VIDIOC_QBUF` with that index shows the frame; with `V4L2_BUF_FLAG_DONE` it drops it.
- The video layer takes the queued frame at the next refresh and shows it one later. Of several frames queued
  within one refresh only the last is shown. When a frame is queued is described in [audio.md](audio.md#sync).
- A frame that is never dequeued stalls the decoder after two frames: without the queue the
  first run decoded one frame, filled the stream buffer and showed `vpts` 0.

## Measured (9 December 2026)

The HDR10 base layer (Main 10, BT.2020, PQ) of the profile 7 sample, 3840x2160 at
24000/1001 fps, cut to 25 s with `filter_units=remove_types=62|63`, played by `aml-play` while
the transparent UI page is on the display:

| Measurement | Result |
|-------------|--------|
| Decoder | `amvdec_h265`, 3840x2160, 24 fps, 0 errors |
| Frames shown | 385 in 16.0 s (24.02 fps); 337 in 14.0 s (24.01 fps) in the second run |
| Release lateness against the presentation time | median 0.1 ms, 95th percentile 0.1 ms, maximum 0.2 ms |
| Video layer counters in steady state | input 23, output 23, dropped 0 per second |
| `/sys/class/tsync/videostarted` | 1 |

The picture itself has not been looked at on the TV; the evidence is the layer counters and
the kernel log (`First I frame decoded`).

## Tools

| File | Purpose |
|------|---------|
| `crates/aml` | library (`HevcDecoder`, `VideoOutput`, `split_access_units`) and the `aml-play` binary |
| `tools/aml-play-on-box.sh` | plays a clip with Kodi stopped (no display is driven, so frames do not advance) |
| `tools/wpe/run-on-box.sh` with `RUN_AFTER` | starts the browser UI, then runs `aml-play` on top of it |

## Playback from the app

The UI's player screen calls `POST /api/play {id}` on open and `POST /api/stop` on leaving. The server resolves the item to a source: the Jellyfin original-file URL (`/Videos/<id>/stream?static=true`, read with range requests) or the file in `LUMON_PLAY_FILE` when Jellyfin is not configured. `GET /api/player` reports state, position, stream format and `hdmi_hdr_status`, and the UI polls it every 500 ms.

Measured on the box with `demo=play` (UI opens the focused item and presses Play) and `p7_fel_woman80s.mkv`: 292 frames shown at position 12.1 s of 120.0 s, 3840x2160 at 23.976 fps, `hdmiHdr` SDR because the AVR's reduced EDID was active (TV off).

## Display mode and HDR

The display mode belongs to the process that owns the DRM device, here the browser: writes to `/sys/class/display/mode` are accepted and ignored while it runs. The browser picks its mode at start-up from `COG_PLATFORM_DRM_VIDEO_MODE`, so a mode change is a browser restart.

`tools/wpe/supervise.sh` (started by `tools/wpe/session.sh`) runs lumon-server and the browser and restarts the browser when the server writes a request file (mode on the first line, page on the second):

1. Play: the session reads the file, finds the mode that fits it (`pick_mode`: 2160p or 1080p at 24, 25, 30, 50 or 60 Hz, only if the display advertises it) and, if the display is in another mode, asks for it and ends in the state `switching`.
2. The browser restarts in that mode on the player screen; the UI calls `/api/play` again and the file plays. The video axis covers the whole mode (`0 0 3839 2159` at 2160p).
3. Stop or end of file: the server asks for 1080p60hz and the detail screen.

Measured on the box with `p7_fel_woman80s.mkv` (3840x2160 23.976 fps, HDR10 base layer): the browser was in 2160p24hz 2 s after Play, `hdmi_hdr_status` read `HDR10-GAMMA_ST2084`, 314 frames were shown at 34 s; after stop the mode was 1080p60hz and the signal SDR again. `session.sh` arms a watchdog on the box that restores 1080p60hz and starts Kodi after the given time plus 25 s, whatever happens to the connection.

A 4K browser with the scripted UI demo (`--scale=2`) hung the box; the player screen at 2160p is light and ran without trouble.

## Dolby Vision

Kodi on CoreELEC enables Dolby Vision through CRTC properties of the DRM device (`dv_enable`, `dv_ll_policy`, `enable_hdr10plus`, and for a profile 7 file the blob `dv_debug` with the commands `enable_fel 1` and `enable_mel 1`), opens the decoder with `dv_enable` set and, for a dual-layer file, on the stream path (`STREAM_TYPE_STREAM`, `nal_skip_policy` 1 instead of 2).

lumon follows the same steps:
- The demuxer reports whether an access unit carries a Dolby Vision RPU (NAL unit type 62) or an enhancement layer (type 63). A file with an RPU is read again with those NAL units kept (`LUMON_NO_DV=1` keeps dropping them and plays the HDR10 base layer). RPU only means `DvMode::Rpu` (frame path), an enhancement layer means `DvMode::Layered` (stream path).
- The CRTC properties can only be set while no process owns the display, and a non-master `modetest` is refused. The player therefore asks for the state in the mode request file (third line: empty, `rpu` or `layered`), and the supervisor sets it with `tools/wpe/drm-set.py` between stopping the browser and starting it again. The values survive the browser's own mode set.
- Stop, the watchdog and the supervisor's exit set `dv_enable=0` before Kodi starts.

Measured on the box with `p7_fel_woman80s.mkv` (profile 7 FEL, 3840x2160 at 23.976 fps) on a TV that advertises Dolby Vision (VSVDB V2): the browser restarted in 2160p24hz with `dv_enable=1`; `hdmi_hdr_status` read `DolbyVision-Std`, `dv_status` 3 and `dv_video_on` 1, and the player showed 801 frames in 48 s of playback; after stop the signal was SDR again.

### Leaving Dolby Vision

The first version switched `dv_enable` off straight after the browser was stopped. That left the engine powered (`dv_status` 3, `dv_video_on` 1, `dv_mode` 1) and the colours of everything afterwards, Kodi included, were wrong until Kodi played and stopped a Dolby Vision file itself. Kodi's close sequence (`CAMLCodec::CloseDecoder`) is the reference:

1. the decoder is closed and the video layer switched off while the display owner still scans out;
2. `tsync/enable` goes back to 1;
3. it waits until `dv_status` and `dv_video_on` read 0 (the engine powers down);
4. `dv_policy` 1, `enable_hdr10plus` 1, `dv_enable` 0, then the `dv_debug` commands `enable_fel 0`, `enable_mel 0`, `force_unmap`.

lumon follows it: stop ends the player first and only then writes the restore request; the supervisor waits for the status properties (`drm-set.py --wait`) before it stops the browser, then applies step 4; the decoder gives `tsync` back when it closes.

## Seeking

`POST /api/seek {"positionMs": n}` continues from a position; the UI sends it for Left (-10 s), Right (+30 s, also with the overlay hidden) and the skip buttons. A seek ends the current segment of the session: the demuxer is opened again and positioned on the last keyframe at or before the target (`HevcDemuxer::seek` reads from six seconds earlier and keeps the access units since the latest keyframe, because the container seek lands on the first frame after a timestamp), the decoder is reset with `codec_reset` as Kodi's reset does (codec and video queue stay open), and the display loop decodes but drops the frames of that keyframe's group before the target. `blackout_policy` is 0 for the session so the last frame stays on screen meanwhile. The position in the status changes at once.

matroska-demuxer 0.8.1 fails to seek in files whose cues carry `CueRelativePosition` (mkvmerge output); `third_party/matroska-demuxer` is the crate with a one-line fix, see its PATCHES.md.

Measured on the box (profile 7 file, Dolby Vision, 2160p24): a jump to 1:00, to 0:10 and to 1:55 landed at 60.9 s, 10.8 s and 118.7 s (the keyframe before the target); the new position is prepared in 64-104 ms and the first frame of the new segment shows 22-237 ms later; the HDMI and Dolby Vision state did not change during the jumps. The TV showed a black flash and the overlay vanishing at each jump. The overlay vanishing comes from the HDMI transmitter: `/sys/class/amhdmitx/amhdmitx0/hdr_mute_frame` (20 by default) mutes the whole output, overlay included, for that many frames whenever the stream restarts. With it set to 0 the overlay stays on screen at a jump, and only the video is black for the restart (the decoder reset, 0.1-0.3 s). The player sets it to 0 once playback has run for 24 frames, so the mute still hides the change of the HDR signalling at the start, and puts it back before the decoder closes at the end. `blackout_policy` 0 and the decoder reset made the flash shorter than closing and reopening the decoder.

### Profile 7 with an enhancement layer

The lossless path (both layers, stream path) works for playback but does not survive a seek well: after the decoder is reset or reopened the picture came back black for seconds, and the decoder counted decode errors (14, 18) in the first second of a new segment. The same file played as its HDR10 base layer seeks perfectly (zero errors), and so does the converted file below.

With the setting `convertDvTo81` (Settings > Video > Convert profile 7 to 8.1) the demuxer drops the enhancement layer (NAL unit type 63) and rewrites each RPU (type 62) to profile 8.1 with the `dolby_vision` crate (the library of dovi_tool, `ConversionMode::To81`); the stream then plays like any single-layer Dolby Vision file on the frame path (`DvMode::Rpu`, `dolbyVisionConverted` true in the status). `crates/aml/tests/p7_rpu.nal` is a real profile 7 RPU (376 bytes, 163 bytes after the conversion) used by the tests. Off keeps both layers. The setting is off by default.

Measured on the box (profile 7 FEL file, converted): `hdmi_hdr_status` `DolbyVision-Std`, `dv_status` 3, `dv_video_on` 1, and jumps to 1:10, 0:40, 0:15, 0:50 and 0:15 again were seen as perfect on the projector, with the overlay staying on screen (`hdr_mute_frame` 0 while the decoder is reset, not reopened).

## Settings

`GET /api/settings` and `POST /api/settings` (a JSON object with the keys to change) read and change the settings, which are kept in the file named by `LUMON_SETTINGS` (`settings.json` in the browser's storage on the box). `GET /api/display` reports what the display supports, read from `hdr_cap` and `dv_cap` of the HDMI transmitter.

| key | default | meaning |
|---|---|---|
| `dolbyVision` | on | output Dolby Vision; off plays the HDR10 base layer |
| `convertDvTo81` | off | play profile 7 files as profile 8.1 |
| `hdr10Plus` | on | output HDR10+ when the display supports it (the supervisor sets `enable_hdr10plus` from the fourth line of the mode request) |

The UI shows them under Settings (Enter on the Settings tab) > Video; a mode the display does not support is shown locked, and a line lists what it does support.
