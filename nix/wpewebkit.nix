# WPE WebKit for lumon-shell, reduced to what the shell uses: the WPE Platform API with the DRM platform, Skia on the GPU, WebGL (ANGLE),
# no video or audio (the UI has none: the movie is on the hardware video layer), no accessibility, no sandbox (the shell starts the web process
# without it, as WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS says today), no GTK, no GStreamer, no WebDriver, no introspection.
# nixpkgs has webkitgtk_6_0 (the same 2.54.3 source tree) but no WPE port, so this is a package of its own, built from the release tarball
# of wpewebkit.org (the same bytes as Debian's orig tarball). `patches` are applied with patch -p1; `lumonGlassSksl` is the SkSL of the
# glass that the patch includes as a C++ header. `ccacheDir` (a directory that exists on the builder, which has no build sandbox: see
# tools/nix/linux-builder.sh) compiles through ccache with that cache, the one that the incremental build of tools/webkit/dev-build.sh uses;
# `precompiledHeaders = false` turns the precompiled headers of CMake off, because the file of a precompiled header holds the paths of the
# build directory, which Nix chooses at random, and ccache can reuse a compile only when that file is the same.
{ lib
, clangStdenv
, fetchurl
, perl
, python3
, ruby
, bison
, cmake
, ccache
, ninja
, pkg-config
, gperf
, gettext
, unifdef
, libxml2
, libxslt
, libsoup_3
, glib
, icu
, harfbuzzFull
, freetype
, fontconfig
, libwebp
, libjpeg_turbo
, libpng
, lcms2
, sqlite
, libgcrypt
, libgpg-error
, libtasn1
, woff2
, hyphen
, libepoxy
, libGL
, libgbm
, libdrm
, libinput
, systemdLibs
, libxkbcommon
, libsysprof-capture
, wayland
, patches ? [ ]
, lumonGlassSksl ? null
, lumonVframeSksl ? null
, ccacheDir ? null
, precompiledHeaders ? true
}:

clangStdenv.mkDerivation (finalAttrs: {
  pname = "wpewebkit";
  version = "2.54.3";

  outputs = [ "out" "dev" ];

  # Can't be linked within a 4GB address space (the same reason as for webkitgtk in nixpkgs).
  separateDebugInfo = true;

  src = fetchurl {
    url = "https://wpewebkit.org/releases/wpewebkit-${finalAttrs.version}.tar.xz";
    hash = "sha256-eHr9Mq4j6sBhYhRlOQ9EpGLodKnrq6C2VSHXI3+opeQ=";
  };

  inherit patches;

  postPatch = ''
    patchShebangs .
  '' + lib.optionalString (lumonGlassSksl != null) ''
    {
      printf '// Generated from glass.sksl during Nix build. Do not edit.\n'
      printf '#pragma once\n\nnamespace WebCore {\n\n'
      printf 'inline constexpr const char* lumonGlassSkSL = R"SKSL(\n'
      cat ${lumonGlassSksl}
      printf ')SKSL";\n\n} // namespace WebCore\n'
    } > Source/WebCore/platform/graphics/skia/LumonGlassShader.h
  '' + lib.optionalString (lumonVframeSksl != null) ''
    {
      printf '// Generated from vframe.sksl during Nix build. Do not edit.\n'
      printf '#pragma once\n\nnamespace WebCore {\n\n'
      printf 'inline constexpr const char* lumonVframeSkSL = R"SKSL(\n'
      cat ${lumonVframeSksl}
      printf ')SKSL";\n\n} // namespace WebCore\n'
    } > Source/WebCore/platform/graphics/skia/LumonVframeShader.h
  '';

  nativeBuildInputs = lib.optional (ccacheDir != null) ccache ++ [
    bison
    cmake
    gettext
    glib # gdbus-codegen
    gperf
    ninja
    perl
    perl.pkgs.FileCopyRecursive
    pkg-config
    python3
    ruby
    unifdef
  ];

  buildInputs = [
    freetype
    fontconfig
    glib
    harfbuzzFull
    hyphen
    icu
    lcms2
    libdrm
    libepoxy
    libgbm
    libgcrypt
    libGL
    libgpg-error
    libinput
    libjpeg_turbo
    libpng
    libsysprof-capture
    libtasn1
    libwebp
    libxkbcommon
    libxml2
    libxslt
    sqlite
    systemdLibs # libudev
    wayland
    woff2
  ];

  propagatedBuildInputs = [ libsoup_3 ];

  cmakeFlags = [
    "-DPORT=WPE"
    "-DCMAKE_BUILD_TYPE=Release"
    "-DENABLE_WPE_PLATFORM=ON"
    "-DENABLE_WPE_PLATFORM_DRM=ON"
    "-DENABLE_WPE_PLATFORM_HEADLESS=ON"
    "-DENABLE_WPE_PLATFORM_WAYLAND=OFF"
    "-DENABLE_WPE_LEGACY_API=OFF"
    "-DENABLE_WPE_QT_API=OFF"
    "-DUSE_SKIA=ON"
    "-DENABLE_INTROSPECTION=OFF"
    "-DENABLE_DOCUMENTATION=OFF"
    "-DENABLE_MINIBROWSER=OFF"
    "-DENABLE_BUBBLEWRAP_SANDBOX=OFF"
    "-DENABLE_JOURNALD_LOG=OFF"
    "-DENABLE_API_TESTS=OFF"
    "-DUSE_LIBBACKTRACE=OFF"
    "-DUSE_ATK=OFF"
    "-DENABLE_ACCESSIBILITY=OFF"
    "-DUSE_FLITE=OFF"
    "-DENABLE_SPEECH_SYNTHESIS=OFF"
    "-DUSE_GSTREAMER=OFF"
    "-DUSE_GSTREAMER_GL=OFF"
    "-DUSE_GSTREAMER_WEBRTC=OFF"
    "-DENABLE_VIDEO=OFF"
    "-DENABLE_WEB_AUDIO=OFF"
    "-DENABLE_MEDIA_SOURCE=OFF"
    "-DENABLE_MEDIA_STREAM=OFF"
    "-DENABLE_ENCRYPTED_MEDIA=OFF"
    "-DENABLE_WEB_RTC=OFF"
    "-DENABLE_GAMEPAD=OFF"
    "-DENABLE_GEOLOCATION=OFF"
    "-DENABLE_SPELLCHECK=OFF"
    "-DUSE_AVIF=OFF"
    "-DUSE_JPEGXL=OFF"
    "-DUSE_OPENJPEG=OFF"
  ] ++ lib.optionals (ccacheDir != null) [
    "-DCMAKE_C_COMPILER_LAUNCHER=ccache"
    "-DCMAKE_CXX_COMPILER_LAUNCHER=ccache"
  ] ++ lib.optional (ccacheDir != null && !precompiledHeaders) "-DCMAKE_DISABLE_PRECOMPILE_HEADERS=ON";

  # Debian builds with the same flags apart from this: the optimiser setting of nixpkgs' clang wrapper is enough.
  requiredSystemFeatures = [ "big-parallel" ];

  meta = {
    description = "WPE WebKit 2.54 with the lumon-glass backdrop filter, reduced to what lumon-shell needs";
    homepage = "https://wpewebkit.org/";
    license = lib.licenses.bsd2;
    platforms = [ "aarch64-linux" ];
  };
} // lib.optionalAttrs (ccacheDir != null) {
  # The wrapper script of the compiler names the compiler in the store, so its content stands for the compiler. The directory of the
  # build is left out of the hash and the paths below the build top are relative (CCACHE_BASEDIR in preConfigure), so the same source
  # compiles to the same cache entry in two Nix builds. CMake compiles WebCore and WebKit with a precompiled header, which ccache accepts
  # with the two kinds of sloppiness (it hashes the header file itself).
  env = {
    CCACHE_SLOPPINESS = "pch_defines,time_macros";
    CCACHE_UMASK = "000"; # the build user of Nix and the root of the devshell write the same cache
    CCACHE_DIR = ccacheDir;
    CCACHE_COMPILERCHECK = "content";
    CCACHE_NOHASHDIR = "1";
    CCACHE_MAXSIZE = "20G";
  };

  preConfigure = ''
    export CCACHE_BASEDIR=$NIX_BUILD_TOP
  '';

  preBuild = ''
    ccache --zero-stats
  '';

  postBuild = ''
    ccache --show-stats
  '';
})
