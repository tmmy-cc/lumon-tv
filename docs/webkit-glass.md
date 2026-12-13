# Liquid glass inside WPE WebKit

The liquid glass of the UI (a drop of glass with a flat top, see `ui/src/liquid-glass.ts`) as a CSS effect of WebKit itself:
`backdrop-filter: lumon-glass(...)` makes any element glass. The patches are C++ because WebKit is; the shader is SkSL, the
tools around it are shell, Python and Rust. The patches are applied by Nix when it builds WPE WebKit: `nix/wpewebkit.nix`, the outputs of `flake.nix`,
`tools/webkit`, `tools/nix` and `ui/src/shaders/glass.sksl` hold everything.

## The WebKit it patches

| | |
|---|---|
| Source | `wpewebkit-2.54.3.tar.xz` of wpewebkit.org (49.6 MB, 535 MB unpacked; the same bytes as Debian's `wpewebkit_2.54.3.orig.tar.xz`, SHA-256 `eHr9Mq4j6sBhYhRlOQ9EpGLodKnrq6C2VSHXI3+opeQ=`). nixpkgs has `webkitgtk_6_0` 2.54.3 (the GTK port) and no WPE port, so `nix/wpewebkit.nix` is a package of its own. The patches apply to the upstream tarball as they are; Debian's four patches (riscv64, x32, sh4, `no-must-tail`) are for other architectures |
| Recipe | CMake and Ninja, clang, `-DPORT=WPE`, Release. Skia, the unified build, the WPE Platform API and GBM are port defaults. `nix/wpewebkit.nix` turns off what the shell does not use: the legacy WPE API (libwpe), the Wayland platform, GStreamer and every media feature (the UI has no `<video>` or `<audio>`), accessibility, speech, gamepad, geolocation, the sandbox, the mini browser, introspection, documentation, AVIF, JPEG XL and OpenJPEG. The WPE Platform API with the DRM and headless platforms stays on |
| Size of the build | 2862 compile steps in a unified build (Skia 840, WebCore about 700 with its style, DOM and bindings targets, ANGLE 294, WebKit 420, JavaScriptCore 212 plus its JIT, WTF 189, bmalloc 168, WPEPlatform 37) and about 9000 ninja steps |
| Build | one build of the reduced package from nothing took 24 minutes on 7 cores of the colima VM (22 GB; with 12 GB the compiler processes were killed for memory at 8 jobs), 8860 ninja steps. The output has `libWPEWebKit-2.0.so.1.11.6` (162 MB), `WPEWebProcess`, `WPENetworkProcess` and `WPEGPUProcess` |
| Disk | 535 MB of source; the whole store of the Nix container (dependencies from cache.nixos.org, the build tree is removed after the build) is about 6 GB |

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

`tools/webkit/patches`, unified diffs against the tarball (`patch -p1`):

| Patch | Files | Added lines |
|---|---|---|
| `0001-filter-operation-lumon-glass.patch` | `FilterOperation.h/.cpp` (`Type::LumonGlass`, `LumonGlassFilterOperation` with blend, equality, dump), `WebCoreArgumentCoders.serialization.in` (the enum) | 69 |
| `0002-css-lumon-glass-function.patch` | `CSSValueKeywords.in`, `CSSProperties.json` (grammar), `CSSLumonGlassFunction.h`, `CSSFilter.h`, `CSSFilterFunctionDescriptor.h`, parser (`consumeFilterLumonGlass`), `StyleLumonGlassFunction.h/.cpp`, `StyleFilter.h`, `Headers.cmake`, `Sources.txt` | 285 |
| `0003-skia-lumon-glass-backdrop-filter.patch` | `SkiaCompositingLayerFilters.h/.cpp` (runtime effect, look from the parameters and the rounded rectangle, reach), `SkiaCompositingLayer.h/.cpp` (the filter is built from filters and rect together, surface and damage outset) | 108 |
| `0004-skia-lumon-video-backdrop.patch` | `LumonVideoBackdrop.h/.cpp` (Unix `SOCK_SEQPACKET` + `SCM_RIGHTS` receiver, `ABGR8888` dma-buf import, `vframe.sksl` GPU decode), `SkiaCompositingLayer.h/.cpp` (backdrop damage, demand signalling, video draw under backdrop root), `ThreadedCompositor.cpp`, `Skia.cmake`, `SourcesSkia.txt` | 428 |

`LumonGlassShader.h` and `LumonVframeShader.h` (the `glass.sksl` and `vframe.sksl` texts as C++ raw strings) are generated by `tools/webkit/gen-shader-header.sh` in `postPatch`, so `ui/src/shaders/` stays the one source of both shaders. The filter works on the Skia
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

`nix build .#packages.aarch64-linux.wpewebkit-glass` builds the patched library on any aarch64 Linux machine with Nix. The patches are
`webkitPatches` in `flake.nix`, applied by `nix/wpewebkit.nix` with `patch -p1`; the generated `LumonGlassShader.h` comes from
`ui/src/shaders/glass.sksl` through `tools/webkit/gen-shader-header.sh`.

The Mac has no Linux builder that the user can reach (the `linux-builder` of nix-darwin answered `Nix daemon disconnected unexpectedly`),
so `tools/nix/linux-builder.sh` runs Nix for aarch64 Linux in a Docker container (colima, 8 CPUs, 22 GB) with the store in the volume
`lumon-nix` and cache.nixos.org as the only substituter:

```sh
tools/nix/linux-builder.sh add-file libMali.valhall.g310.so   # once: the Mali library of the box, see below
tools/nix/linux-builder.sh build wpewebkit-glass lumon-shell-nix lumon-wpe-closure
tools/nix/linux-builder.sh export lumon-wpe-closure build/lumon-wpe.tar.gz
```

| Output | What it is |
|---|---|
| `wpewebkit-glass` | WPE WebKit 2.54.3 with the three patches |
| `wpewebkit-plain` | the same without the patches |
| `mali-g310` | the Mali userspace of the box |
| `lumon-shell-nix` | `lumon-shell` linked against the glibc of the closure, with a wrapper that puts the closure's libraries on `LD_LIBRARY_PATH`, the Mali library first |
| `lumon-wpe-closure` | the closure of `lumon-shell-nix` as `lumon-wpe.tar.gz`: 77 store paths, 437 MB, 149 MB compressed (`wpewebkit` 159 MB, Mali 49 MB, glibc 48 MB, ICU 40 MB, glib 18 MB) |

The release build compiles everything in about 24 minutes. For work on the patches and the shader, the incremental build below rebuilds
the library in about 10 seconds.

## Incremental build

The release build compiles 8860 ninja steps in 24 minutes whatever the change. `tools/nix/linux-builder.sh dev` keeps one source tree and
one build directory in the Docker volume `lumon-webkit-dev`, so a change of a patch or of the shader recompiles the files it touches and
links the library again (about 10 seconds).

```sh
tools/nix/linux-builder.sh dev build        # sync the tree with tools/webkit/patches and glass.sksl, configure once, ninja
tools/nix/linux-builder.sh dev overlay      # build/lumon-wpe.tar.gz + the rebuilt files -> build/lumon-wpe-dev.tar.gz
CLOSURE=build/lumon-wpe-dev.tar.gz tools/webkit/nix-on-box-smoke.sh
tools/nix/linux-builder.sh dev compare      # the library of the build against the one of wpewebkit-glass
tools/nix/linux-builder.sh dev shell        # a shell in the environment, in the source tree (gdb, ccache and git are there)
tools/nix/linux-builder.sh dev status       # the commits of the tree, the ccache statistics, the disk use
```

`build/lumon-wpe.tar.gz` is the export of `lumon-wpe-closure` (see Building). The box test reads the tarball that `overlay` writes through
`CLOSURE`; the box, its rules and `nix-on-box-smoke.sh` are otherwise unchanged.

### What it is made of

- **Environment.** `devShells.aarch64-linux.webkit` of `flake.nix` is the derivation of `wpewebkit-glass` with its phases not run
  (`overrideAttrs` adds gdb, git, `llvmPackages.bintools`, patchelf, strace, tar and xz, and passes `-fuse-ld=lld` in the linker flags).
  The compiler, the hooks (`separateDebugInfo` among them), the inputs, `cmakeFlags` and the patches are the ones of the release package,
  so there is one list of each; linking uses wrapped `lld` for fast rebuilds while the release package keeps GNU ld. `linux-builder.sh dev`
  writes the environment with `nix print-dev-env` on every call and sources `tools/webkit/dev-build.sh` in it, which runs the functions
  `unpackPhase`, `patchPhase` and `cmakeConfigurePhase` of that derivation.
- **Source tree.** `/work/wpewebkit-2.54.3` is a git repository: the tag `upstream` is the tarball and the tag `base` is the tree after
  `postPatch` (the shebang rewriting). `sync` builds the tree for `tools/webkit/patches/*.patch` in a temporary index with `git apply
  --cached`, then writes it with `git read-tree -m -u`, which rewrites the files whose content differs and no others, and commits the
  result. Changing one line of a patch touches the one file the line belongs to, and so does going back. A tree with edits (`git diff`)
  is not synced unless `LUMON_DEV_FORCE=1`, so changes made in `dev shell` are not lost.
- **Shader header.** `LumonGlassShader.h` is generated from `ui/src/shaders/glass.sksl` into a temporary file and moved into the tree when its
  content differs from the header in the tree. Only `SkiaCompositingLayerFilters.cpp` includes it.
- **Configuration.** The configure step is `cmakeConfigurePhase` with the `cmakeFlags` of `nix/wpewebkit.nix` (one list) plus
  `-DENABLE_UNIFIED_BUILDS=OFF`, so one changed file is one compile. The flags are stored beside the build directory; a change of them
  runs CMake again. `LUMON_DEV_UNIFIED=1` selects a second build directory (`build-unified`) with the unified build of the release
  package. Release type and debug information are those of the package: `-ggdb` and compressed debug sections from `separateDebugInfo`;
  `overlay` strips the debug sections (`strip -S -p`, as the fixup of the Nix build does).
- **ccache.** The compiler launcher is ccache with the directory `/work/ccache` (20 GB at most), `CCACHE_COMPILERCHECK=content`, no
  build directory in the hash, paths below the build top relative (`CCACHE_BASEDIR`), and the sloppiness `pch_defines,time_macros` that
  the precompiled headers of WebCore and WebKit need (without it every compile that uses a precompiled header is uncacheable: 87 % of the
  calls of the first build). The devshell keeps the precompiled headers, which make a single compile take 2 seconds.
- **Output for the box.** `overlay` unpacks the closure tarball once into `/work/closure`, takes every ELF file of its `wpewebkit` store
  path (`libWPEWebKit-2.0.so.1.11.6`, `libWPEInjectedBundle.so`, `WPEWebProcess`, `WPENetworkProcess`, `WPEGPUProcess`, `WPEWebDriver`) that
  the build directory has under the same name, strips it, gives it the RPATH of the closure's file, replaces the closure's file when the
  content differs, and writes the tarball again with the layout of `lumon-wpe-closure` (sorted, owner 0, time 0, gzip level 1). A rebuild
  after one change replaces `libWPEWebKit-2.0.so.1.11.6` only.
- **Release build with the same cache.** `tools/nix/linux-builder.sh cached-build wpewebkit-glass` evaluates the flake with
  `LUMON_CCACHE_DIR=/work/ccache` (`--impure`), which gives `wpewebkit-glass` the ccache launcher and the same settings, and mounts the
  volume `lumon-webkit-dev`. The builder has no build sandbox; the build user of Nix writes the directory (`CCACHE_UMASK=000`, and the
  script opens the permissions of the directory). A precompiled header holds the paths of the build directory, which Nix chooses at
  random for every build, so the cached release build compiles without precompiled headers (`precompiledHeaders = false` in
  `nix/wpewebkit.nix`) and ccache reuses every compile of an earlier build with the same preprocessed source. The pure `build` and
  `export` of the flake use no ccache and give the store paths that the closure of the box is made of; `cached-build` gives other store
  paths with the same sources.

### Equal libraries

`dev compare` takes the library of the build (debug stripped) and `libWPEWebKit-2.0.so.1.11.6` of the pure `wpewebkit-glass`. The
unified and the non-unified build compile different units, so the files are not byte-identical; the comparison is by what the library is.

| | devshell (not unified, lld) | `wpewebkit-glass` (unified, GNU ld) |
|---|---|---|
| file size | 162 328 520 | 162 009 784 (+0.20 %) |
| defined dynamic symbols | 1335 | 1335, the same names |
| undefined dynamic symbols | 2257 | 2258 (`lld` omits the unused `__environ@GLIBC_2.17`) |
| needed libraries | the same | the same |
| `LumonGlass` symbols in the symbol table | 43 | 43 |
| text of `glass.sksl` in the library | equal | equal |
| `.text`, `.rodata`, `.eh_frame` | 88.33 MB, 4.40 MB, 11.32 MB | -0.43 %, -1.77 %, +0.92 % |

### Numbers

Colima VM with 8 CPUs and 22 GB, `-j7`, WPE WebKit 2.54.3 with the three patches.

| Devshell, 16 017 ninja steps (not unified, lld) | time |
|---|---|
| tree setup (unpack, git, shebangs) | 10 s |
| first full build | 75 min 36 s (ninja 4535 s) |
| rebuild after no change | 2 to 3 s |
| rebuild after one line of `glass.sksl` | 9 s: the header changes, `SkiaCompositingLayerFilters.cpp` compiles in 2 s, `libWPEWebKit` and four small binaries link in 6 s (6 s on a ccache hit) |
| rebuild after one line of the glass C++ file in the patch | about 9 s, the same steps |
| rebuild after a header that 189 compiles include changed | 277 s (measured with GNU ld) |
| `overlay` | 5 to 9 s |

| Release build of `wpewebkit-glass`, 8860 ninja steps (unified) | time | ccache hits |
|---|---|---|
| pure `build` (no ccache) | 22 to 24 min | |
| `cached-build`, precompiled headers on, cache holds the devshell's entries only | 24 min 18 s | 1275 of 2802 |
| the same after one comment line of the patch changed | 21 min 34 s | 1276 of 2803 |
| `cached-build` without precompiled headers, empty cache for these compiles | 25 min 26 s | 1276 of 2783 |
| the same after one code line of the glass C++ file changed | 2 min 18 s | 2778 of 2783 |
| the same after one comment line changed | 2 min 15 s | 2779 of 2783 |

A release build after a small edit takes 2 minutes 18 seconds with a warm cache, a tenth of the cold build; the link of the library is
70 seconds of it. The 1276 hits of the cold builds are compiles that the devshell build had put into the cache (the sources that CMake
does not compile with a precompiled header). The library of the cached build has 162 010 168 bytes, that of the pure build 162 009 784.

**Memory and disk.** The devshell links `libWPEWebKit-2.0.so` with `lld` and peaks at 5.2 GB of container memory on a one-file rebuild.
The release build links with GNU ld and the debug sections of `separateDebugInfo`, reaching 9.4 GB of resident memory (the largest value
of a sample every 5 seconds; the container reached 20 GB during the full build, page cache included); one compiler process takes up to 3.2 GB with the non-unified build. The VM that the tables above ran in has 8 CPUs and 22 GB; 12 GB
let the compiler processes of the Nix build be killed at 8 jobs. `LUMON_DEV_JOBS` sets the number of ninja jobs (7). The volume
`lumon-webkit-dev` holds 9.0 GB of source tree and build directory, 4.7 GB of ccache and 0.4 GB of closure; each `cached-build` output adds
0.6 GB to the store volume `lumon-nix`. The VM disk is 96 GB; with both volumes and the three cached builds 44 GB were free.

## The Mali userspace

`nix/mali-g310.nix` packages `libMali.valhall.g310.so` (r44p0), copied from the box (`/usr/lib/libMali.valhall.g310.so`) and added to the
store with `nix-store --add-fixed sha256` (a `requireFile`; the blob is not distributed). It provides EGL, GLESv2 and GBM in one file and
imports `libdrm`, `libwayland-client` and `libwayland-server` 0.26, `libstdc++`, `libgcc_s` and glibc 2.28 symbols only. nixpkgs' `wayland`
1.26.0 has every `wl_*` symbol that the blob imports, `autoPatchelfHook` finds all five libraries, and glibc 2.44 of the closure is newer than
the glibc 2.28 that the blob needs. The package links `libEGL.so.1`, `libGLESv2.so.2` and `libgbm.so.1` to the blob.

libepoxy is built to open `libEGL.so.1` in the Mali package (`LIBGL_PATH`); WebKit and the shell reach the vendor library through
`LD_LIBRARY_PATH`, where it comes before the libglvnd and libgbm that were used to build. The same list is what a NixOS service sets
for the shell.

## Smoke tests

- `tools/webkit/smoke-in-container.sh <dir under $HOME>` loads `glass-smoke.html` (the panel of the harness as `backdrop-filter:
  lumon-glass(0.25 1.4167 0.12 2 0.1 0.24 0.03)` over the harness's backdrop picture) in the headless platform of the built library
  (`headless-smoke.py`, ctypes) with Mesa's softpipe GL in place of the Mali library, and compares the frame with the Skia harness
  (`compare-capture.py`). The patched compositor draws the glass: the mean difference inside the panel is 0.02 of 255, the 99th percentile
  1.0, the flat top and the area outside the panel are identical; the picture is `glass-harness/reference/webkit-nix-headless.png`.
  Mesa's llvmpipe is not usable in the container: its JIT emits SVE/SME instructions for the host CPU (Apple M4) and the process dies with
  SIGILL; softpipe has no JIT. The closure has no `shared-mime-info`, so a `file://` page has no type; the UI is served over http by
  `lumon-server`.
- `tools/webkit/nix-on-box-smoke.sh` runs the closure on the box in `/storage/lumon-nix-test` (bind mounts of `/dev`, `/proc`, `/sys` and
  `/run/udev`, the page served by the box's Python) in two runs: the still page and the page with animated arguments (`?anim=1`). It
  refuses to run unless `/api/player` is idle, stops `lumon.service` for the test, because the player owns the display, starts it again
  also when it fails, and prints the state before and after. It finds the processes of the closure by their root directory.
  Results of the last run (Mali blob identical to the packaged one, SHA-256 `bbcc35ca...`):
  - `LUMON_LOG_GL=1` makes the shell log the GL renderer it gets: `Mali-G310 OpenGL ES 3.2 v1.r44p0-wayland-drm-g310-dmaheap-aarch64-...`;
    `libMali.so` is mapped in the shell, the web process and the network process.
  - Resident memory with the still page: shell 66 MB, web process 250 MB, network process 52 MB; during the animation 57, 232 and 43 MB.
  - The plane (1920x1080 XR24) against the Skia harness: mean difference 0.03 of 255 in the panel, 99th percentile 1.0, maximum 40
    (single rim pixels), the area outside the panel 0.02.
  - The transition: 40 captures over the 16 progress steps of the paused animation and the running CSS transition. The distance of the panel
    from its state at progress 0 grows with the progress, 3.9, 6.5, 8.2, 9.6, 10.9, 11.5, 12.1, 13.0, 14.1, 14.9 (of 255) at 0.1 to 1.0, and
    a capture on the way up and on the way down at the same progress is identical; the largest step is the first (2.6 times the mean).
    The captures of the running transition lie between the two ends. The shell log has no error.
  The closure's `mali-g310` links `libEGL.so.1` and `libGLESv2.so.2` to the blob; `smoke-in-container.sh` points them at Mesa for its
  test and puts them back when it ends, because the same store path goes to the box.

## The glass of the UI as a CSS filter

`ui/src/css-glass.ts` turns it on with the query parameter `cssglass=1` where `CSS.supports("backdrop-filter", "lumon-glass(...)")` is true, that
is in the patched WebKit only; otherwise the page keeps its glass layers (`glass-panel.tsx`) and the snapshot handshake. `lumonGlassArgs` in
`liquid-glass.ts` derives the seven arguments from `BEZEL_SHARE` and `defaultLook`; the setting "Glass dimming" is the argument `darken`
(`dimToDarken`), set as the custom property `--lumon-glass` on the root. Every glass element gets the class `cg` instead of `gl`: the active
tab, the pills of the details, the dialogs (settings, power, context menu) and the player's transport buttons, menus and info window. They
need no glass layer, no snapshot of the screen and no holes in `.scene`, `.dialog-scrim` or the OSD gradients; a dialog is shown at once and
the page keeps its own `.scrim-top` and `.scrim-bottom` gradients. With "Liquid glass" off the frosted CSS look stays.

The backdrop of a glass is the page below it up to the nearest ancestor that is a backdrop root (opacity below 1, filter, mask, clip path,
`will-change` of those). The screens animate their opacity (`.page-in`, `.hero-in`) while they come in, so a tab or pill glass inside sees only its
screen for those 460 ms and is translucent; the dialogs sit outside the animated wrappers and see the scene and the scrim.

### Measured on the box (Mali G310, 1920x1080, WebKit 2.54.3 with the patches)

Cost of the filter, `tools/webkit/glass-bench.html` through `nix-on-box-run.sh`: panels stacked over a backdrop that moves on every frame, the
frames the shell presents per second give the cost per panel (a panel under 16.7 ms does not show):

| Panel | per frame |
|---|---|
| 1540x940 (the settings dialog), `lumon-glass()` | about 19 ms (50, 26 and 18 frames per second with 1, 2 and 3 panels) |
| 1540x940, `brightness(1.1)` and `blur(20px)` | about 7 and 10 ms |
| 800x600 (the power dialog), `lumon-glass()` | about 8 ms |

Of the 19 ms about 7 are the filter mechanism (painting the backdrop into a surface and drawing it back), 5 the geometry and lighting of the
shader, 5 the frost rings; the size of the surface does not matter (the reach of 400 px against 5 px changes nothing). A cost shows only on the frames
in which something under the glass changes (damage tracking): the clock under a dialog costs one such frame a second. `LUMON_GLASS_SKSL=<file>`
makes the patched WebKit load the SkSL from a file, for trying a shader on the box without a build; a version with the gradient of the field in
place of the differences and without `pow` is 8 % cheaper and equal to the shader within 7 levels (`build/bench-web/s4.sksl`, not adopted).

Looks and latency, `tools/webkit/compare_glass.py` (three sessions of the box's own supervisor: its own root file system, the closure with the old
path, the closure with `cssglass=1`; the UI driven by keys, the display plane captured in each state, six open and close cycles of each dialog):

| | old path (stock WebKit) | old path (closure) | CSS glass |
|---|---|---|---|
| settings dialog, key to second frame | 255 ms median | 256 | 100 |
| context menu | 205 ms | 222 | 76 |
| refreshes missed in the session | 20 | 21 | 6 |
| web process PSS | 255 MB | 263 | 227 |

Pictures against the old path, mean absolute difference per channel and share of pixels that differ by more than 16: home 0.04 (0.06 %), details
0.07 (0.11 %), context menu 0.57 (0.36 %), settings 2.0 (1.6 %). The differences are the clock (it ticks) and the bend: the old path bends the
artwork with a stand-in for the page, the filter bends the page itself, scrim and all, so the screen behind the dialog is live.

## The video layer as a backdrop

With `lumon-shell --video-backdrop` (or `LUMON_VIDEO_BACKDROP=1`), the shell runs a `SOCK_SEQPACKET` server (`crates/lumon-shell/src/video_feed.rs`,
path exported in `LUMON_VIDEO_SOCKET`) that polls `/dev/vframe_dmabuf` and sends the 72-byte frame metadata together with the two plane dma-buf
descriptors over `SCM_RIGHTS`. Only handles travel; video pixels never enter user space.

- **Demand gating.** `SkiaCompositingLayer::paint` reports whether `backdropRectsInFrame` is non-empty to `LumonVideoBackdrop::setDemand`, which
  writes a single demand byte (`1` or `0`) back to the shell. While no glass element is visible (e.g. OSD hidden during playback), the shell
  stops polling `/dev/vframe_dmabuf`.
- **Single GPU decode per picture.** On the first `paintBackdrop` after a new frame arrives, `LumonVideoBackdrop` imports both dma-buf planes
  into the shared EGL display as 4-byte-texel `DRM_FORMAT_ABGR8888` `EGLImage`s, wraps them as `SkImage`s with `GrBackendTextures::MakeGL` and
  a null color space, runs `ui/src/shaders/vframe.sksl` (`LumonVframeShader.h`) into an RGBA8 `SkSurface`, waits for the GPU decode (`GrSyncCpu::kYes`),
  and closes both descriptors and temporary textures immediately. All glass elements in the frame share the resulting `SkImage`.
- **Backdrop compositing.** `SkiaCompositingLayer::paintBackdrop` draws the decoded `SkImage` (contain-fit over opaque black letterbox bars)
  into the backdrop filter's offscreen surface before painting the backdrop root's subtree. OSD gradients and scrims composite over the video
  inside the glass, while pixels outside glass elements stay transparent on the main page framebuffer so the hardware video plane shows through.
- **Damage and wake-up.** When a frame arrives or clears, `LumonVideoBackdrop` triggers `ThreadedCompositor::requestComposition(CompositionReason::VideoFrame)`
  and `SkiaCompositingLayer::paint` adds `backdropRectsInFrame` to `frameDamage`.
