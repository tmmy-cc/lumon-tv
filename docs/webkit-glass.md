# Liquid glass inside WPE WebKit

The liquid glass of the UI (a drop of glass with a flat top, see `ui/src/liquid-glass.ts`) as a CSS effect of WebKit itself:
`backdrop-filter: lumon-glass(...)` makes any element glass. The patches are C++ because WebKit is; the shader is SkSL, the
tools around it are shell and Rust. Everything is in `tools/webkit`, `ui/src/shaders/glass.sksl` and this document.

## The WebKit it patches

| | |
|---|---|
| Package | Debian `wpewebkit` 2.54.3-1 (what `/storage/wpe-next` runs: `libwpewebkit-2.0-1 2.54.3-1`, `libWPEWebKit-2.0.so.1.11.6`, 125.6 MB) |
| Source | `wpewebkit_2.54.3.orig.tar.xz` (49.6 MB, 535 MB unpacked) and `wpewebkit_2.54.3-1.debian.tar.xz` from `deb.debian.org/debian/pool/main/w/wpewebkit`; four Debian patches (riscv64, x32, sh4, `no-must-tail`), none in graphics |
| Recipe | `debian/rules`: CMake and Ninja, `-DPORT=WPE`, Release, clang, `-g1`, `-DENABLE_MINIBROWSER=ON -DENABLE_WPE_QT_API=OFF -DUSE_LIBBACKTRACE=OFF -DENABLE_BUBBLEWRAP_SANDBOX=ON`, `-DENABLE_DOCUMENTATION=ON` only with the doc package. Skia, the unified build, the WPE Platform API (DRM, headless, Wayland) and GBM are port defaults and on |
| Size of the build | 2862 compile steps in a unified build (Skia 840, WebCore about 700 with its style, DOM and bindings targets, ANGLE 294, WebKit 420, JavaScriptCore 212 plus its JIT, WTF 189, bmalloc 168, WPEPlatform 37) and about 9000 ninja steps |
| Compile time | ten unified bundles of WebCore and JavaScriptCore, compiled one at a time on an Apple silicon core in the container, took 3 to 24 s each (mean 8 s, objects of 0.1 to 1.8 MB); 2862 steps at that rate are about 6 core-hours, so roughly 1 to 1.5 hours of wall time on 4 to 6 cores plus the link of the 125 MB library. The 369 non-unified objects of the `check` build (WTF, bmalloc and the patched files) took about a quarter of an hour on 3 cores |
| Memory | one compile job needed under 2 GB in the `check` build on the 5.9 GB VM with 3 jobs; the link of `libWPEWebKit` and the unified bundles of the JavaScript bindings have not been measured at more than 4 jobs |
| Disk | 535 MB of source, `check` build 754 MB, about 25 to 30 GB estimated for a full build with objects, ccache and packages |

Only `libWPEWebKit-2.0.so.1.11.6` carries the change; the web process executables are small and link it.

## Where the effect hooks in

WPE 2.54 composites with Skia by default (`UseSkiaForComposition` is true for WPE; `WEBKIT_USE_SKIA_FOR_COMPOSITION=0` selects
TextureMapper). The compositor thread of the web process walks the layer tree in `SkiaCompositingLayer`
(`Source/WebCore/platform/graphics/skia`).

- `backdrop-filter` is composited natively: `paintBackdrop` paints the subtree of the backdrop root (the nearest ancestor that is a
  backdrop root, else the page) into a GPU surface, filters it with `SkImages::MakeWithFilter`, and draws the result through an
  anti-aliased clip of the element's rounded rectangle. The layer's own content is drawn after it, so the order is scene below, glass,
  content above. Opacity of the element is the alpha of that draw; transforms are the transform of the layer.
- `SkiaCompositingLayerFilters::create` maps `FilterOperation`s to `SkImageFilter`s (blur, brightness and the other CSS functions work
  this way). It is the one place where a filter function becomes a Skia filter.
- The geometry of the element reaches the layer as `m_backdrop.clipRect`, a `FloatRoundedRect` snapped to device pixels, set by
  `RenderLayerBacking::updateBackdropFiltersGeometry` from the border box and `border-radius`.
- Damage tracking is on for WPE (`PropagateDamagingInformation`): the compositor repaints only what changed, and a backdrop filter is
  damaged when something under it changes. A glass over a static scene costs nothing per frame; a clock that ticks under the glass
  re-renders the glass.
- Reference filters (`backdrop-filter: url(#id)`) are not composited: `RenderLayerBacking::updateBackdropFilters` refuses them
  (`!hasReferenceFilter()`). An SVG filter route (`feDisplacementMap`, `feGaussianBlur`, `feColorMatrix` with a map from `feImage`)
  would need that refusal lifted, a filter surface path in the Skia compositor and a displacement map per element size; it cannot
  produce the flat top, the three-channel dispersion and the ring frost of the shader in one pass, so it is not used.

## `lumon-glass()`

```css
backdrop-filter: lumon-glass(0.25 1.4167 0.12 2 0.1 0.24 0.03);
```

Seven `<number>`s: `bezel strength dispersion frost frost-edge darken lift`.

| Parameter | Meaning |
|---|---|
| `bezel` | from the edge to the flat top, as a share of the shorter side of the element (0.25 is `BEZEL_SHARE`) |
| `strength` | the shift of the picture at the edge, in bezels (170 / 120 of `defaultLook`) |
| `dispersion` | extra shift of red and blue against green, as a fraction |
| `frost` | blur radius at the flat top, px |
| `frost-edge` | blur radius at the edge, in bezels (at least `frost`) |
| `darken`, `lift` | tint towards the ink colour and brightening, 0 to 1 |

The corner radius is the `border-radius` of the element; the size is its border box. The parameters interpolate like the numbers of
`drop-shadow()`, so `transition: backdrop-filter` and keyframes work; `from` and `to` of `none` start from all zeros, which bends and tints
nothing. `lookFor` of `liquid-glass.ts` is `bezel = 0.25`, `strength = 170 / 120`, `frost = 2`, `frost-edge = 12 / 120`, `darken` from
`dimToDarken`, `lift = 0.03`. In `filter` the function parses and renders nothing.

The shader reads the picture beyond the element (at the rim the picture is pulled in from outside), so the surface that the backdrop is
painted into is larger than the element by `strength * (1 + dispersion) + frost-edge + 2` px (`backdropReach`); the damage of the glass
covers that outset too.

## The patches

`tools/webkit/patches`, quilt format, added to `debian/patches` by `build.sh` and applied to the exact source (`quilt push -a`):

| Patch | Files | Added lines |
|---|---|---|
| `0001-filter-operation-lumon-glass.patch` | `FilterOperation.h/.cpp` (`Type::LumonGlass`, `LumonGlassFilterOperation` with blend, equality, dump), `WebCoreArgumentCoders.serialization.in` (the enum) | 69 |
| `0002-css-lumon-glass-function.patch` | `CSSValueKeywords.in`, `CSSProperties.json` (grammar), `CSSLumonGlassFunction.h`, `CSSFilter.h`, `CSSFilterFunctionDescriptor.h`, parser (`consumeFilterLumonGlass`), `StyleLumonGlassFunction.h/.cpp`, `StyleFilter.h`, `Headers.cmake`, `Sources.txt` | 285 |
| `0003-skia-lumon-glass-backdrop-filter.patch` | `SkiaCompositingLayerFilters.h/.cpp` (runtime effect, look from the parameters and the rounded rectangle, reach), `SkiaCompositingLayer.h/.cpp` (the filter is built from filters and rect together, surface and damage outset) | 108 |

`LumonGlassShader.h`, the `glass.sksl` text as a C++ raw string, is generated by `tools/webkit/gen-shader-header.sh` when
`build.sh` prepares the source, so `ui/src/shaders/glass.sksl` stays the one source of the shader. The filter works on the Skia
compositor only; the TextureMapper path ignores it.

## The shader

`ui/src/shaders/glass.sksl` is `glass.frag` for Skia: the picture is the child shader `backdrop` (`eval` at the pixel coordinates of the
filter's local space, which the patch sets up as layer pixels through `makeWithLocalMatrix`), there are no video, PQ or page-scrim
branches, and the output has no alpha of its own at the rim because the anti-aliased clip cuts the rounded rectangle. Where the backdrop
is transparent (a transparent page over the video layer) the glass is the translucent dark panel with the same rim and glow that
`glass.frag` draws for the source "none"; the alpha of the backdrop at the pixel mixes the two. The flat top takes
one tap, the start of the bevel one tap per channel, the edge four, seven and four taps.

`tools/webkit/glass-harness` (Rust, `skia-safe` 0.158, Skia m158; the WebKit bundles Skia m154) compiles the SkSL, runs it on the
Skia CPU raster the way `paintWithFilter` does (surface outset by the reach, local matrix from layer units to surface pixels, anti-aliased
rounded clip) over a grid-and-circles picture, and `compare.sh` renders the same picture and panel (800x420, radius 48, bevel 105) with
`glass.frag` in headless Chromium:

| | Skia | WebGL |
|---|---|---|
| panel | `reference/skia.png` | `reference/webgl.png` |

`reference/webgl-skia-diff.png` shows WebGL, Skia and the difference times 8. Inside the panel the mean absolute difference per channel is
0.14 of 255, the 99th percentile 1.0 and the flat top is identical; the largest differences (45) are single pixels on the thin rim.
`glass-harness --compile file.sksl` compiles any runtime shader; `glass-harness --decode-test` runs `ui/src/shaders/vframe.sksl`
(below) over synthetic planes and compares it with the CPU conversion (largest difference 0 of 255).

## Building

`tools/webkit/build.sh [prepare | check | build | shell]` runs in the `lumon-webkit-build` image (`Dockerfile`: Debian testing, the
build dependencies of the `wpewebkit` source package, ccache, quilt) with the sources and ccache in the Docker volume
`lumon-webkit-work` and the packages in `build/webkit/out`.

- `prepare` downloads the three source files, checks their SHA-256 against the `.dsc`, unpacks, adds and applies the patches and writes
  `LumonGlassShader.h`.
- `check` configures with the unified build off and compiles the translation units that the patches touch (`FilterOperation`,
  `SkiaCompositingLayer`, `SkiaCompositingLayerFilters`, `StyleLumonGlassFunction`, `StyleFilter`, the filter parser and
  `CSSFilterRenderer`). All of them compile on aarch64 with clang, without a warning.
- `build` runs `dpkg-buildpackage -B` with `nocheck nodoc` and ccache and copies `libwpewebkit-2.0-1_2.54.3-1+lumon1_arm64.deb` and the
  other packages to `build/webkit/out`. `libwpewebkit-2.0-1` replaces the Debian package in `/storage/wpe-next` (same soname and
  version of the library).

## The video layer as a backdrop

What the 2.54 source offers for putting the frame of `/dev/vframe_dmabuf` under the page as the root backdrop of the glass:

- `DMABufBuffer` and `CoordinatedPlatformLayerBufferDMABuf` import dma-bufs into the shared EGL display
  (`DMABufBuffer::createEGLImage`, `BitmapTexturePool::createTextureForImage`) and `CoordinatedPlatformLayerBufferYUV::skiaImage` wraps GL
  textures as `SkImage`s with `GrBackendTextures::MakeGL`. They import planes as R8 and GR88; on this Mali only 4-byte texels (ABGR8888,
  as `crates/vframe-gl` imports them) work.
- `CompositionReason::VideoFrame` and `ThreadedCompositor::requestComposition` (callable from any thread, under a lock) make the
  compositor thread composite without a rendering update of the main thread; this is how the video of GStreamer is shown.
- The frame arrives in the web process as handles only: the shell holds `/dev/vframe_dmabuf` and could send the two plane descriptors
  and the 112-byte `vfd_get_frame` over a Unix socket with `SCM_RIGHTS`.
- `vframe.sksl` is the decode pass of `crates/vframe-gl` as a runtime effect with two child shaders for the planes (nearest sampling,
  4-byte texels, no colour conversion): un-swap with the endian mask, range, matrix, tone map of PQ. It costs three texture reads and
  about 100 ALU operations per output pixel, so it runs once per picture into an RGBA8 image (as the Rust pass does, 4 to 7 ms for the full
  frame; scissored to the glass rectangles it costs what they cover), not once per tap of the glass.
- The WPE Platform API delivers one buffer per frame: `wpe_view_render_buffer(view, buffer, damage)`; the web process sends one buffer
  per frame through `AcceleratedSurface` (`RenderTargetShareableBuffer::sendFrame`, `FrameDone`, `ReleaseBuffer`).
