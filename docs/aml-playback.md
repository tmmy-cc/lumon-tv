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
- Access units are written with `codec_checkin_pts_us64` and `codec_write`. The stream is
  split at access unit delimiters (`hevc_metadata=aud=insert`).

## The frame queue

With the frame-based AMVIDEO path the decoder does not show frames by itself. Decoded frames
are handed to the V4L2 device `/dev/video10`:

- `VIDIOC_DQBUF` (type `VIDEO_CAPTURE`, no buffer setup) returns the next frame: its index and
  its presentation time, packed as `tv_sec << 32 | tv_usec` in microseconds.
- `VIDIOC_QBUF` with that index shows the frame; with `V4L2_BUF_FLAG_DONE` it drops it.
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

The UI's player screen calls `POST /api/play {id}` on open and `POST /api/stop` on leaving. The server resolves the item to a source: the Jellyfin original-file URL (`/Videos/<id>/stream?static=true`, read with range requests) or the file in `LUMEN_PLAY_FILE` when Jellyfin is not configured. `GET /api/player` reports state, position, stream format and `hdmi_hdr_status`, and the UI polls it every 500 ms.

Measured on the box with `demo=play` (UI opens the focused item and presses Play) and `p7_fel_woman80s.mkv`: 292 frames shown at position 12.1 s of 120.0 s, 3840x2160 at 23.976 fps, `hdmiHdr` SDR because the AVR's reduced EDID was active (TV off).

## Display mode and HDR

The display mode belongs to the process that owns the DRM device, here the browser: writes to `/sys/class/display/mode` are accepted and ignored while it runs. The browser picks its mode at start-up from `COG_PLATFORM_DRM_VIDEO_MODE`, so a mode change is a browser restart.

`tools/wpe/supervise.sh` (started by `tools/wpe/session.sh`) runs lumen-server and the browser and restarts the browser when the server writes a request file (mode on the first line, page on the second):

1. Play: the session reads the file, finds the mode that fits it (`pick_mode`: 2160p or 1080p at 24, 25, 30, 50 or 60 Hz, only if the display advertises it) and, if the display is in another mode, asks for it and ends in the state `switching`.
2. The browser restarts in that mode on the player screen; the UI calls `/api/play` again and the file plays. The video axis covers the whole mode (`0 0 3839 2159` at 2160p).
3. Stop or end of file: the server asks for 1080p60hz and the detail screen.

Measured on the box with `p7_fel_woman80s.mkv` (3840x2160 23.976 fps, HDR10 base layer): the browser was in 2160p24hz 2 s after Play, `hdmi_hdr_status` read `HDR10-GAMMA_ST2084`, 314 frames were shown at 34 s; after stop the mode was 1080p60hz and the signal SDR again. `session.sh` arms a watchdog on the box that restores 1080p60hz and starts Kodi after the given time plus 25 s, whatever happens to the connection.

A 4K browser with the scripted UI demo (`--scale=2`) hung the box; the player screen at 2160p is light and ran without trouble.
