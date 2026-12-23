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
into a Jellyfin player that starts straight into its own interface:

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

A Rust server and a React UI. The UI reproduces the Lumon skin and runs in `lumon-shell`, a browser on a patched WPE WebKit,
on the box's display plane, the video on the layer below it. The server (`lumon-server`) keeps a local copy of the Jellyfin
library in sync, serves the UI and its data, starts and restarts the shell, and drives the hardware decoder through the
kernel's own `/dev/amstream_*` interface. The box runs a read-only NixOS image with A/B root slots. Roadmap and open work: [PLAN.md](PLAN.md).

## Parts

| Path | Content |
|------|---------|
| `crates/jellyfin` | Jellyfin client (`ureq`, checked against Jellyfin 12.4.0; the token goes in the `Authorization` header, the only place Jellyfin 12 accepts it): sign-in, mapping of API items to the UI's data shape (tracks, Dolby Vision profile, Atmos, ids, episodes, cast and crew, media segments), images, and `Library::sync`: items saved since the last run plus reconciliation of removals against the full id list |
| `crates/ratings` | IMDb, Rotten Tomatoes and Metacritic scores from OMDb with a file cache; the scores of TV shows, which OMDb lacks, from MDBList after a sign-in with the phone |
| `crates/server` | `lumon-server` (axum): serves the built UI, the library (`/api/rows`, `/api/item/:id`, `/art/:id/:file`), playback (`/api/play`, `/api/pause`, `/api/seek`, `/api/stop`, `/api/player`), the settings and what the display supports (`/api/settings`, `/api/display`, `/api/audio`), the Jellyfin and MDBList accounts, the Seerr proxy for requests (`/api/seerr/...`, see [docs/seerr.md](docs/seerr.md)), users, ratings, power, locale, and the phone remote's `/remote/`, `/api/key`, `/api/text`, `/api/remote`; HDMI-CEC volume and TV power over `/dev/aocec`; supervises `lumon-shell`; see [docs/library.md](docs/library.md), [docs/remote.md](docs/remote.md), [docs/input.md](docs/input.md) and [docs/locale.md](docs/locale.md) |
| `crates/aml` | Amlogic hardware decoder through the kernel's `/dev/amstream_*` and `/dev/amvideo` interface, the frame queue of `/dev/video10`, demuxing (Matroska, MP4, AVI, MPEG-TS/PS, FLV, Ogg, ASF), display mode, HDR and Dolby Vision signalling, seeking, passthrough of Dolby Digital, Dolby Digital Plus, DTS and Dolby TrueHD, and `aml-play`; see [docs/aml-playback.md](docs/aml-playback.md) and [docs/audio.md](docs/audio.md) |
| `crates/lumon-shell` | `lumon-shell`, the browser that shows the UI on the box: WPE WebKit's WPE Platform API, the page buffers on the display plane without a copy, and the glass layer over the video; see [docs/lumon-shell.md](docs/lumon-shell.md) |
| `crates/lumon-splash` | the boot animation, drawn on `/dev/fb0` until the shell takes over |
| `crates/vframe-cap`, `crates/vframe-gl` | the frame of the video layer read from user space and turned into a GL texture, for the glass over the video; see [tools/kernel/README.md](tools/kernel/README.md) |
| `ui/` | React 19, TypeScript, Vite. Home, Detail and Player screens at 1920x1080, scaled to the window; settings, user switch and power dialogs; Apple TV style text entry; keyboard and controller navigation; liquid glass, audio and subtitle menus, skip intro and next episode prompts; scores and Dolby Vision and Atmos marks on the details page; German and English |
| `ui/public/remote/` | The phone remote: a buildless PWA with a swipe area, Back, Select and Options buttons, volume, and a text field that follows the TV's text entry; see [docs/remote.md](docs/remote.md) |
| `nix/` | The NixOS image and module (`nix/nixos`), the kernel, the Amlogic drivers, the Mali userspace and the patched WebKit; see [docs/nixos-image.md](docs/nixos-image.md) |
| `tools/webkit/` | The WebKit patches for the glass (`patches/`) and the checks of the glass rendering; see [docs/webkit-glass.md](docs/webkit-glass.md) |
| `tools/kernel/` | Out-of-tree kernel modules for the video layer capture and their notes |
| `tools/wpe/` | Probes for the box: DRM properties, frame buffer and video layer capture, tile and frame-rate checks |
| `tools/mock-services.py` | A mock Jellyfin and OMDb for trying the server and the UI on a development machine |
| `tools/remote-check.py` | Drives the phone remote and the UI in WebKit against a running server |
| `tools/seerr-check.py` | Drives the Seerr screens (search row, request dialog, cancel, retry, settings) in WebKit against a fake server and Seerr |

## Design rules

- Motion uses `transform` and `opacity` only. These are composited on the GPU without
  repainting, which is what holds the frame rate on the box.
- Dialogs and menus are liquid glass drawn by a shader (WebGL in the page, or the shell's own glass pass over the video);
  with the setting off, or without WebGL, a simple frosted look with baked textures (`ui/public/glass`) is used.
- The UI runs on its own with the bundled fixture (`ui/fixtures/library.json`) and
  switches to `/api/rows` when the server answers.

## Develop

Everything runs in the flake's dev shell:

```sh
nix develop                              # Rust, Node, Python and the tools of the repository
cd ui && npm install && npm run dev      # UI on http://localhost:5173
cd ui && npm run build                   # ui/dist
cargo test --workspace                   # Rust tests
cd ui && npm test                        # UI tests
```

`lumon-server` reads `LUMON_BIND`, `LUMON_REMOTE_BIND`, `LUMON_WEB`, `LUMON_CACHE`, `LUMON_SETTINGS`, `LUMON_ART`, `LUMON_RATINGS`,
`LUMON_TELEMETRY`, `JELLYFIN_URL`, `JELLYFIN_TOKEN`, `JELLYFIN_USER`, `OMDB_KEY`, `LUMON_MDBLIST_CLIENT_ID`, the power commands
`LUMON_POWER_OFF` and `LUMON_POWER_REBOOT` and, without Jellyfin, `LUMON_FIXTURES`. `tools/mock-services.py` stands in for Jellyfin
and OMDb on a development machine. The full list is in the header of `crates/server/src/main.rs`.

## The box

The box runs the NixOS image of [docs/nixos-image.md](docs/nixos-image.md), built for the Xiaomi TV Box S 3rd Gen and 86 other Amlogic devices:

```sh
nix build .#packages.aarch64-linux.lumon-usb-image-s7d_s905x5m_xiaomi_3rd_gen   # a USB image to flash
```

The image boots into `lumon-server` and `lumon-shell`. A later version goes onto the other root slot with `lumon-ota apply`
and takes effect at the next reboot. The settings, the library copy and the artwork live on a data partition and survive updates.
HDMI-CEC volume, switching the TV on at start and standby at power off are settings under Settings > HDMI control, all off by default.

## Tests

`cargo test --workspace` has 396 Rust tests (aml 137, jellyfin 34, server 118, shell 76, ratings 12, vframe-cap 8, vframe-gl 10, splash 1); `npm test` in `ui/` has 87 tests of
the text entry, the details marks, the player prompts, the keyboard, the power dialog and the Seerr request rules. They cover the IEC 61937
packers against FFmpeg's output, the audio thread with a fake sound card, the clock and the frame release, the demuxers and the player's
track choice, the Jellyfin mapping and sync against a mock server, the artwork cache, the OMDb and MDBList clients (the key never in an error),
the settings and account endpoints, the CEC frames and the power actions.

## License

GPL-2.0-only, matching the Lumon skin the look is taken from. Inter is under the SIL
Open Font License.
