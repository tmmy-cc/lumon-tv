# Optional format logos

The UI draws simplified fallback marks of its own for Dolby Vision, Dolby Atmos, HDR10+, DTS, DTS-HD, DTS:X, Auro-3D, and Rotten Tomatoes.

The names it looks for: `dolby-vision`, `dolby-atmos`, `dolby` (the wordmark), `hdr10-plus`, `auro-3d`, `rt-fresh`, `rt-rotten`, and for the audio mark of the player `dts` (DTS), `dts-hd-ma` (DTS-HD Master Audio) and `dts-x` (DTS:X). The DTS files are for a dark screen: light lettering. DTS-HD High Resolution has no file of its own and is always drawn.

No third-party trademarked or separately licensed logo artwork is distributed in this repository. For local builds, you may supply your own optional SVG/PNG files via `services.lumon.extraLogos` or `lumon-tv.lib.mkUiWithLogos` (all `*.svg` and `*.png` files in this directory are gitignored).
