<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/logo-dark.svg">
    <img src="docs/images/logo-light.svg" alt="Lumon TV" width="392" height="64">
  </picture>
</p>

<p align="center">A Jellyfin player for Amlogic TV boxes, with a 10-foot interface of liquid glass,<br>
hardware 4K playback with Dolby Vision, HDR10+ and Atmos, and a remote on the phone.</p>

![The home screen: the title in focus over its backdrop, Continue Watching below](docs/screenshots/home.jpg)

Lumon TV turns an Amlogic box (developed on a Xiaomi TV Box S 3rd Gen, S905X5M with a Mali-G310 GPU)
into a Jellyfin player that starts straight into its own interface instead of Kodi:

- **The library from Jellyfin**: Continue Watching, Next Up, recently added movies and shows, favourites and search,
  with a local copy kept in sync so that the screens open at once. Watched state, resume points and favourites are
  per Jellyfin user, and a user switch asks "Who's watching?" after the box was left alone.
- **Details that matter on a TV**: logos, backdrops, IMDb, Rotten Tomatoes and Metacritic scores, age ratings,
  cast & crew, and marks for 4K, Dolby Vision, HDR10+, Dolby Atmos and the audio format of the file.
- **Hardware playback** through the box's own decoder: 4K HEVC with HDR10, HDR10+ and Dolby Vision (profile 7
  files included), the display switched to the frame rate of the film, and passthrough of Dolby Digital (Plus),
  Dolby TrueHD with Atmos and DTS to the receiver.
- **A phone remote**: a web app served by the box with a swipe area, Back, Select, Options, volume and a text field
  that follows the TV's text entry; HDMI-CEC for the receiver's volume and to switch the TV on and off.
- **An appliance, not a distribution**: a read-only NixOS image with A/B slots for updates over the network
  (see [docs/nixos-image.md](docs/nixos-image.md)), German and English.

| | |
|---|---|
| ![The details of a movie with scores, Dolby Vision and Atmos marks and the cast](docs/screenshots/movie.jpg) | ![The details of a series with its seasons and episodes](docs/screenshots/series.jpg) |
| ![The player's controls over a Dolby Vision episode](docs/screenshots/player.jpg) | ![The settings in a window of glass](docs/screenshots/settings.jpg) |

<p align="center"><img src="docs/screenshots/remote.jpg" alt="The phone remote" width="295"></p>

The screenshots show the UI with a real Jellyfin library; the artwork belongs to the films' and series' owners.

## How it is built

The repository is `lumon-tv`; the crates are `lumon-server`, `lumon-shell`, and `lumon-splash`, and the service is `lumon.service`.

A Rust server and a React UI. The UI reproduces the Lumon skin and runs in WPE WebKit on the box's display plane,
the video on the layer below it; the server keeps a local copy of the Jellyfin library in sync, serves the UI and
its data, and drives the hardware decoder. Roadmap and open work: [PLAN.md](PLAN.md).

## Parts

| Path | Content |
|------|---------|
| `crates/jellyfin` | Jellyfin client (`ureq`): sign-in, mapping of API items to the UI's data shape (tracks, Dolby Vision profile, Atmos, ids, episodes), images, and `Library::sync`: items saved since the last run (`MinDateLastSaved`) plus reconciliation of removals against the full id list |
| `crates/ratings` | IMDb, Rotten Tomatoes and Metacritic scores from OMDb with a file cache |
| `crates/server` | `lumon-server` (axum): serves the built UI, `/api/rows`, `/api/item/:id`, `/art/:id/:file` (artwork fetched from Jellyfin and cached), `/api/ratings`, `/api/power`, `/api/settings`, `/api/jellyfin`, `/api/player`, and the phone remote's `/remote/`, `/api/key`, `/api/text`, `/api/remote`; see [docs/library.md](docs/library.md) and [docs/remote.md](docs/remote.md) |
| `crates/aml` | Amlogic hardware decoder through `libamcodec` (bindings generated from CoreELEC's headers, loaded with dlopen), the frame queue of `/dev/video10`, Matroska demuxing, display mode, HDR and Dolby Vision signalling, seeking, passthrough of Dolby Digital, Dolby Digital Plus, DTS and Dolby TrueHD, and `aml-play`; see [docs/aml-playback.md](docs/aml-playback.md) and [docs/audio.md](docs/audio.md) |
| `ui/` | React 19, TypeScript, Vite. Home, Detail and Player screens at 1920x1080, scaled to the window; settings and power dialogs; Apple TV style text entry; keyboard and controller navigation; glass controls, audio and subtitle menus, a glass progress bar; scores and Dolby Vision and Atmos marks on the details page |
| `ui/public/remote/` | The phone remote: a buildless PWA with a swipe area, Back, Select and Options buttons and a text field that follows the TV's text entry; see [docs/remote.md](docs/remote.md) |
| `crates/lumon-shell` | `lumon-shell`, the browser that shows the UI on the box: WPE WebKit's WPE Platform API, the page buffers on the display plane without a copy; see [docs/wpe-on-coreelec.md](docs/wpe-on-coreelec.md) |
| `tools/wpe/` | Root filesystems with WPE WebKit for the box, test sessions, frame-rate reports and the rendering checks (`check-render.sh`); see [docs/wpe-on-coreelec.md](docs/wpe-on-coreelec.md) |
| `tools/fetch-artwork.sh` | Downloads posters, cards, backdrops and logos of the fixture items from Jellyfin (they are not in git) |
| `tools/aml-play-on-box.sh`, `tools/gen-aml-bindings.sh` | play a clip on the box; regenerate the libamcodec bindings |
| `tools/mock-services.py` | A mock Jellyfin and OMDb for trying the server and the UI on a development machine |
| `tools/remote-check.py` | Drives the phone remote and the UI in WebKit against a running server |
| `tools/shot.sh` | Screenshots the built UI at exactly 1920x1080 with headless Chrome |

## Design rules

- Motion uses `transform` and `opacity` only. These are composited on the GPU without
  repainting, which is what holds the frame rate on the box.
- Glass surfaces are baked textures (`ui/public/glass`, generated by
  `~/Development/skin-lumon-local`), the same ones the Kodi skin uses.
- The UI runs on its own with the bundled fixture (`ui/fixtures/library.json`) and
  switches to `/api/rows` when the server answers.

## Develop

```sh
tools/fetch-artwork.sh                   # artwork for the fixture items
cd ui && npm install && npm run dev      # UI on http://localhost:5173
cd ui && npm run build                   # ui/dist
cd ui && npx vite preview --port 4173 & tools/shot.sh home.png '{"row":1}'
```

Rust builds and tests run in the `rust:1` image, which is aarch64 on this Mac and
produces the binary the box runs:

```sh
docker run --rm -v "$PWD":/work -v lumon-cargo:/usr/local/cargo/registry -v lumon-target:/target \
    -e CARGO_TARGET_DIR=/target -w /work rust:1 cargo test --workspace
docker run --rm -v "$PWD":/work -v lumon-cargo:/usr/local/cargo/registry -v lumon-target:/target \
    -e CARGO_TARGET_DIR=/target -w /work rust:1 \
    sh -c 'cargo build --release -p lumon-server && mkdir -p build && cp /target/release/lumon-server build/'
```

`lumon-server` reads `LUMON_BIND`, `LUMON_REMOTE_BIND`, `LUMON_WEB`, `LUMON_CACHE`, `LUMON_TELEMETRY`,
`JELLYFIN_URL`, `JELLYFIN_TOKEN`, `JELLYFIN_USER` and, without Jellyfin,
`LUMON_FIXTURES` (see the header of `crates/server/src/main.rs`).

## Run on the box

```sh
tools/wpe/build-rootfs-next.sh           # once: Debian testing rootfs with WPE WebKit 2.54 in /storage/wpe-next
LUMON_PLAY_FILE=/storage/videos/sync90.mkv LUMON_PLAY_FILE_FORCE=1 \
    tools/wpe/session.sh ui/dist "index.html?demo=1&telemetry=1&video=1" 75 | tools/wpe/summarize.py
tools/wpe/check-render.sh --parts tour,tiles,anim,overlay,inject,soak --runs 2   # rendering checks, report in tools/wpe/results
```

A session stops the player of the box, shows the page with `lumon-shell`, and starts the
player again. `?video=1` makes the player page transparent so that the video layer shows through it, `?demo=1` drives the UI with
a key press every 650 ms, and `?telemetry=1` reports the frame rate to the server.

## Lumon TV as the box's player

See [docs/box.md](docs/box.md): `tools/box/install.sh` makes Lumon TV start at boot instead of Kodi, `tools/box/uninstall.sh` undoes it.

## Measured on the box (12 December 2026)

`lumon-shell` on WPE WebKit 2.54 (Debian testing chroot) on CoreELEC 22, Mali-G310, a monitor at 1080p60, GPU rasterisation;
the rendering checks are in [docs/wpe-on-coreelec.md](docs/wpe-on-coreelec.md).

| Workload | Result |
|----------|--------|
| The UI under the scripted demo (a key press every 650 ms, transitions overlapping) | 57.8 fps on the display while the picture moves (97 of 2650 refreshes missed), home transitions 53 fps |
| Damaged tiles, alpha holes | none in 282 resting pictures and three tours of every screen |
| Start | first frame 550 to 620 ms after the start of `lumon-shell` |
| Memory (PSS) | `lumon-shell` 30 MB, web process 240 to 380 MB, network process 38 MB, `lumon-server` 3 MB; no rising trend over 30 minutes |
| Faults | a killed web process or a change of the display mode: the picture moves again after 0.6 to 5.3 s |
| Hardware video: 3840x2160 HDR10 HEVC through `libamcodec`, UI on the plane at the same time | 385 frames in 16.0 s (24.02 fps), frames released 0.1 ms late at the median and 0.2 ms at worst, video layer 23 in, 23 out, 0 dropped per second |

Sizes: `lumon-server` 2.3 MB (stripped aarch64), UI JavaScript 241 KB (77 KB gzip),
CSS 10 KB, `lumon-shell` 0.5 MB, root filesystems 465 MB (`/storage/wpe`) and 490 MB (`/storage/wpe-next`) on disk.

## Tests

`cargo test --workspace`: 173 Rust tests (aml 82, jellyfin 24, ratings 6, server 58, shell 3) and `npm test` in `ui/`:
32 tests of the text entry, the details marks and the power dialog. They cover the IEC 61937
packers against FFmpeg's output, the audio thread with a fake sound card, the clock and the frame release, the demuxer and the player's
track choice, the Jellyfin mapping and sync against a mock server, the artwork cache, the OMDb client and
cache (the key never in an error), the settings and account endpoints and the power actions.

## License

GPL-2.0-only, matching the Lumon skin the look is taken from. Inter is under the SIL
Open Font License.
