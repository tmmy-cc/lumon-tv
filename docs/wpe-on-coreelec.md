# WPE WebKit on the CoreELEC box

How the UI is shown on the box's display, and how it is checked.

## Engines

| Engine | Program | Root filesystem | Presentation |
|---|---|---|---|
| `lumon-shell` (default) | `crates/lumon-shell`, a Rust program on WPE WebKit's WPE Platform API | `/storage/wpe-next`: Debian testing, WPE WebKit 2.54 | the buffers of the web process go to the primary plane by atomic commits, without a copy |
| `cog` | `cog` 0.18.4 with its DRM platform | `/storage/wpe`: Debian trixie, WPE WebKit 2.48 | cog copies each frame with GLES into its own scanout buffer and flips one page at a time |
| `ultralight` | `lumon-shell-ultralight` (not used) | `/storage/wpe` | CPU rendering into dumb buffers |

`tools/wpe/supervise.sh` uses `lumon-shell` when `/storage/wpe-next/usr/local/bin/lumon-shell` exists, `cog` otherwise;
`UI_ENGINE` fixes the choice (the drop-in `tools/box/lumen.service.d-wpe.conf` sets `lumon-shell`). Debian trixie's WPE WebKit
is built without the WPE Platform API, which is why lumon-shell has a root filesystem of its own.

## lumon-shell

```
lumon-shell --url <url> [--mode 1080p60hz | --mode 1920x1080@60] [--alpha] [--glass | --glass-test] [--card /dev/dri/card0]
```

- `--mode` sets the display mode before WebKit opens the display (the DRM platform of WPE keeps the mode it finds);
  `--alpha` makes the page background transparent, so that the video plane below shows through the player screen.
  The page buffers are `AR24` (ARGB8888) on plane `osd0`, whose pixel blend mode is Pre-multiplied.
- `--glass` offers the page liquid glass over the video and over a snapshot of the page (the supervisor passes it unless `GLASS=0`;
  `--glass-test` shows a procedural picture where the video would be); see "The glass layer of the shell" below.
- No input: the page reads the keys of the remote and the controller from the server (`/api/input`).
- A refused frame (WebKit logs `Failed to render frame` and stops presenting) makes the view again; six within a minute
  end the shell with status 3, and the supervisor starts it again. A web process that ends is loaded again.
- SIGHUP reloads the page; SIGTERM and SIGINT end the shell within half a second and leave the mode as it is.
- Every two seconds of motion it logs `frames: flips=<n> missed=<n> longest_ms=<ms>`; at start the time to its first frame.
- The WebKit, GLib and libdrm functions are loaded at run time (`crates/lumon-shell/src/wpe.rs`, signatures checked against
  the headers of WPE WebKit 2.54), so it builds with the other programs of the flake and needs nothing at build time.
- 0.5 MB (stripped aarch64), first frame 550 to 620 ms after the start, 30 MB PSS; the web process 240 to 380 MB, the
  network process 38 MB.

The environment in `supervise.sh`: `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1` (no bubblewrap in the chroot) and
`WEBKIT_SKIA_ENABLE_CPU_RENDERING=0` (Skia rasterises on the GPU).

### The glass layer of the shell

With `--glass` the view has a script message handler `glass` (`window.webkit.messageHandlers.glass`; it exists only then). The page
posts one JSON text per change (`postMessage(JSON.stringify(message))`, at most 16 KiB, `"v":1`); a wrong message is logged and ignored as
a whole. The shell answers every message, and every change of its state, by running a script in the page that sets
`window.lumonGlass = {active, reason, snapshot}` and dispatches the event `lumonglass` (`detail`: the same object).

Panels (`crates/lumon-shell/src/glass.rs`):

```
{"v":1,"page":{"w":1920,"h":1080},"source":"video"|"page"|"none",
 "scrim":{"r":6,"g":7,"b":10,"a":0.78},
 "panels":[{"x":110,"y":768,"w":72,"h":72,"r":36,"a":1}],
 "look":{"bezel":120,"strength":170,"dispersion":0.12,"frost":2,"frostEdge":12,"darken":0.24,"lift":0.03}}
```

- `page` is the size of the page in CSS px; panels and look are in the same px. `panels` runs from the back to the front, at most 16;
  `r` is the corner radius, `a` the opacity of the element (0..1, default 1), a panel at 0 is not drawn. `look` is the base look, every
  field optional; the shell derives the bevel (25 % of the shorter side) per panel like `lookFor` in `liquid-glass.ts`. `scrim` is
  used by `source:"page"` only.
- `source:"video"` shows the frame on the video layer, decoded on the GPU from `/dev/vframe_dmabuf` (HDR tone mapped by the shader);
  without that frame the glass is translucent. `source:"page"` shows the snapshot of the page that the shell holds (see below) with the
  scrim mixed in, and is translucent while the shell holds none. `"none"` is translucent.
- The picture of the video reaches the glass as SDR R'G'B': the decode pass of `crates/vframe-gl` reads the chroma pairs in the order the
  endian mask of the plane leaves them (the `format` of `/dev/vframe_dmabuf` names the order in memory, and mask 7 reverses each pair),
  expands the range, applies the matrix and tone maps a PQ picture once (BT.2020 to BT.709 in linear light, SDR white at 203 nits, the
  curve on the largest channel so that the hue is kept). Over the video the glass is dimmed by a neutral tint, and the two dark gradients of
  the player controls are put over the picture with the opacity `a` of the panel, as the page draws them around it.
- `active` is true while the shell draws the glass; the page then draws those panels transparent. While it is false the page draws
  its own glass. `reason` names why the glass is off after a failure. The shell starts its pass with the first panel (about half a
  second), keeps it until the page reloads and retries after 1 s and 2 s when it fails, giving up after three failures in a row. Frames
  without a panel go to the display as they are.
- Each panel is drawn from the newest message when the next page frame is presented. A page that moves or fades a panel posts the
  measured rectangle and opacity on every animation frame of the transition.

Snapshot of the page, for dialogs and menus that open over the cards and rows of a screen:

1. The page renders one frame without the dialog and its scrim and waits two animation frames, so that this frame is on the display.
2. It posts `{"v":1,"op":"snapshot","id":N}` with `N` > 0 and a new number for each dialog.
3. The shell copies the page buffer that is on the display on the GPU into a texture of its own, as soon as the display has flipped to
   it (no CPU copy), and answers with `window.lumonGlass.snapshot === N`. It gives the request up after 1.5 s and then answers with
   `snapshot: 0` and a `reason`; the first request after a start also sets the pass up, which takes about half a second.
4. The page waits for `snapshot === N` for at most 600 ms. Then it shows the dialog and its scrim and posts the panels of the dialog
   with `"source":"page"` and the `scrim` of its CSS (`rgba(6,7,10,0.78)` in the app). When the snapshot did not come, it shows the dialog
   with its own artwork glass.
5. The shell bends the snapshot at the panels: the same refraction, dispersion and frost as over the video, flat inside the inner
   border. The picture is the page without the dialog, so the scene beneath must not change while the dialog is open (the clock does).
6. When the dialog closes the page posts `{"v":1,"op":"snapshot","id":0}` (or panels with another `source`); the shell drops the snapshot.

`tools/wpe/glass-test.html` is a reference page for both: `?dialog=1&auto=1` opens and closes a dialog over a grid of cards every
4 s, key `d` toggles it; without `dialog` it shows three panels over the video (`?move=1` moves one, `?hide=1` sends an empty list).
`LUMEN_GLASS_DEBUG=1` (through `EXTRA_ENV`) logs each composed frame (time, first panel position and opacity), deferred page frames and
the end of extra commits; every two seconds of glass activity the shell logs a `glass:` line with the pictures, page frames, extra
commits and the time of decode, glass layer and blit, how far the glass picture is behind the video layer and the time from a new
picture to the flip that shows it.

## GPU stack

The box's EGL, GLESv2 and GBM entry points are all in the Mali blob (`libMali.valhall.g310.so`, r44p0). `build-rootfs.sh` and
`build-rootfs-next.sh` replace Debian's Mesa with symlinks to a copy of it and use the box's own libwayland 0.26, which the
blob was built against (Debian's 0.23 crashed in the compositor thread). libepoxy prints `No provider of eglReleaseThread found`
once at start-up with this blob; it has no effect.

## Rendering checks

`tools/wpe/check-render.sh [--engine lumon-shell|cog] [--parts ...] [--runs 2]` runs them against the box, one session per part,
and writes `report.md`, `results.json` and the pictures to `tools/wpe/results/<time>-<engine>/` (git-ignored). Each session
stops the player of the box and starts it again afterwards; the report notes the state of the box after each.

| Part | What it does | What counts as a defect |
|---|---|---|
| `tour` | drives the UI by `POST /api/key` through every screen: the boot animation, the home rows, the context menu, the tabs (movies, TV shows, favourites, search with its text entry), the seven settings pages and the time zone list, the power dialog, the details of a movie and of a series with its episode row, the player with each of its six menus, the progress bar and without controls. The page reports its state (`?probe=1`); after each step the display plane is captured (`fb-dump.py`) and headless Chrome renders the same state (`?still=1&stateFrom=`) | per 32 x 32 tile: a mean difference above 6 levels against the nearest pixel of a 3 x 3 neighbourhood (flagged), a colour shift above 8, banding of a smooth gradient, pixels that are transparent where the reference is opaque (alpha holes); the clocks are masked |
| `tiles` | `tools/wpe/tiles.html`: a closed round of keys through home and detail with five resting places, for 300 s | a resting picture that is none of the five (`tile-check.py`) |
| `anim` | the scripted demo (`?demo=1`, a key every 650 ms) | missed refreshes while the picture moves, counted from the page flips in the kernel (`FLIP_TRACE=1`) |
| `soak` | random keys for 30 minutes (no actions: no Enter in dialogs and menus) with a capture every minute | the page changed its state and no frame reached the display for 15 s; a memory trend; refused frames |
| `overlay` | plays the test clip under the player screen, with and without the controls | opaque pixels in the middle of the screen, where the video shows |
| `inject` | kills the web process, and changes the display mode under the browser | the time until the picture moves again |

The monitor on the box offers 1080p modes only (`/sys/class/amhdmitx/amhdmitx0/disp_cap`), so the checks ran at 1080p60.

## Results (12 December 2026, monitor at 1080p60)

| | lumon-shell | cog 0.18.4 (patched: alpha, overlapping frames) |
|---|---|---|
| tile damage (pictures at rest with defects) | 0 of 282 | 13 of 281 |
| tour: alpha holes / colour-shifted tiles | 0 / 0 in each of 3 runs | 0 / 202 and 59 tiles (21838 pixels) / 272 |
| tour: flagged tiles | 189 in each run, all in downscaled artwork (see below) | 2148 and 911 |
| player over the video: opaque pixels in the middle | 0 | 0 and 2656 |
| demo: frames on the display while moving | 57.8 fps (97 of 2650 refreshes missed) | 57.9 fps |
| demo: home transitions (page frames) | 53.0 fps | 56.5 fps |
| web process killed | picture moves again after 0.6 to 2.2 s | does not move again within 45 s |
| display mode changed under the browser | 2.6 to 5.3 s | does not move again within 45 s |
| soak, 30 minutes (3 runs) | no frozen picture, 0 refused frames, PSS 296 to 374 MB without a rising trend | not run |

The flagged tiles of lumon-shell are artwork scaled down by about two (480-pixel posters in 210-pixel cards, logos): WebKit's
Skia scales bitmaps bilinearly without mipmaps, Chrome smooths them, so the box shows the same pictures slightly sharper.
The content of these tiles is complete. One "frozen" alarm in a soak came from keys that changed nothing; the check now
counts a freeze only when the page reported new states.

The page's layers: the scrims are drawn into the two crossfading backdrop layers, one backdrop serves home and detail, and
a card renders again only when its focus changes. With lumon-shell that raised the demo from 56.8-57.1 to 57.8 fps on the
display and the home transitions from 49.4-49.8 to 53.0 fps; Ultralight renders both versions alike (at most 2 pixels differ
by 3 levels).

## Files

| File | Purpose |
|------|---------|
| `crates/lumon-shell` | the browser |
| `tools/wpe/build-rootfs-next.sh` | builds `/storage/wpe-next` (Debian testing, WPE WebKit 2.54) and unpacks it on the box |
| `tools/wpe/build-rootfs.sh` | builds `/storage/wpe` (Debian trixie, cog, WPE WebKit 2.48) |
| `tools/wpe/build-cog-alpha.sh`, `cog-drm-alpha.patch` | cog's DRM module with an alpha-capable output and overlapping frames |
| `tools/wpe/supervise.sh`, `session.sh` | the supervisor of the player and test sessions |
| `tools/wpe/check-render.sh`, `render_check.py` | the rendering checks |
| `tools/wpe/tiles.html`, `tile-check.py` | the tile damage test |
| `tools/wpe/fb-dump.py`, `fb2png.py` | capture the display planes and convert them |
| `tools/wpe/video-cap.py` | reads one frame of the video layer through `/dev/amvideocap0` |
| `tools/wpe/summarize.py` | statistics of a session's frame reports |
| `tools/wpe/drm-props.py`, `drm-crtc.py`, `drm-set.py` | DRM properties of the planes and the CRTC |

## Colour check over HDR video

`POST /api/note` (body = text, empty clears it) makes the player screen show the text large in rainbow colours with a strip of
pure sRGB swatches under it; `GET /api/player` returns it as `note`. With the stock VPP settings (`gamut_conv_enable=0`,
`sdr_saturation_offset=20`, `hdr_policy=1`, `sdr_ref_mode=0`) the overlay colours look right over the HDR10 file at 2160p24.

## Reading the video layer

`/dev/amvideocap0` returns the picture on the video layer, scaled by the GE2D engine into RGB: set the width, height
(`_IOW('V', 2, int)`, `_IOW('V', 3, int)`), the capture point `CAP_FLAG_AT_END` (`_IOW('V', 6, int)`) and the wait
(`_IOW('V', 5, u64)`), then `pread` width x height x 3 bytes. `tools/wpe/video-cap.py` does this and writes a PPM. The rate
follows the video (20 reads of any size take 0.83 s for a 24 fps film) and one read takes about a millisecond.

- H.264 at 1920x1080 returns the exact picture (colour bars, frame counter and time stamp are readable).

## Liquid glass

The dialogs and menus are drawn as a drop of glass by a fragment shader on the GPU (WebGL in the page, `ui/src/shaders/glass.vert`
and `glass.frag`, placement in `ui/src/liquid-glass.ts`, renderer in `ui/src/glass-panel.tsx`). The top of the drop is flat: inside
the inner border (`bezel`, 25 % of the object's shorter side inside its edge) the picture behind it is not disturbed. From the inner to the outer border the
picture is looked up at a position shifted along the edge normal (up to 170 px at the edge), with a stronger split of the colour
channels and a wider frost the nearer the edge; the profile is `edgeProfile` (zero slope at the inner border, steep at the rim).
- Over a screen the glass bends the artwork behind it (cover fit and the page's scrims, so it shows what is really there).
- Over the video the page cannot read the frame: the video layer is not part of the page. There the glass is a translucent dark
  panel with the same lit rim until the browser's GPU layer draws it; the frame of the video layer is never copied into user space.
- Without WebGL (the Ultralight shell) the CSS glass stays.
- Development: `?glassart=<image>` puts an image behind the glass on a screen, `?videoframe=<image>&videoaspect=WxH` stands in for
  the video frame; a grid image shows the disturbance.

### HEVC frames

- HEVC returns a scrambled picture at every size. The S7D video layer has a linear MIF, so `VD1_IF0_CANVAS0`, which
  `amvideocap` reads, does not name the canvases of the frame, and the HEVC decoder gives the planes only in
  `canvas0_config`. With `double_write_mode` 0 the frame is AFBC compressed and has no planes; `0x10` gives a full-size
  8-bit NV21 frame (the display becomes 8-bit); `3` keeps the 10-bit AFBC picture on the display and adds an
  uncompressed 960x540 NV21 copy in `canvas0_config`. `tools/kernel/README.md` describes the two readers that take the
  frame from there (`vframe-cap` and the `amvideocap_cpu` module).

### The page side of the dialogs over a screen

With the shell's glass (`window.webkit.messageHandlers.glass`) a dialog on the home or details screen opens in four steps
(`useSnapshotGate` in `ui/src/glass-panel.tsx`): the page renders a frame without the dialog, waits two animation frames, posts
`{op:"snapshot", id}` and waits up to 600 ms for `window.lumonGlass.snapshot === id`; then it shows the dialog and posts the
dialog's panels with `source:"page"` and the scrim of the dialog layer. The shell draws the glass of those panels from the
snapshot under the page, so the page cuts the screen beneath the dialog and the scrim out where the glass is (a `clip-path` hole
on `.scene` and `.dialog-scrim`, with the stage background transparent). When the dialog closes the page posts `snapshot` id 0.
Without an answer the dialog keeps the artwork glass of the page. `?mockshell=1` stands in for the shell on a desktop.
