# WPE WebKit for lumon-shell, reduced to what the shell uses: the WPE Platform API with the DRM platform, Skia on the GPU, WebGL (ANGLE),
# no video or audio (the UI has none: the movie is on the hardware video layer), no accessibility, no sandbox (the shell starts the web process
# without it, as WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS says today), no GTK, no GStreamer, no WebDriver, no introspection.
# nixpkgs has webkitgtk_6_0 (the same 2.54.3 source tree) but no WPE port, so this is a package of its own, built from the release tarball
# of wpewebkit.org (the same bytes as Debian's orig tarball). `patches` are applied with patch -p1; `lumonGlassSksl` is the SkSL of the
# glass that the patch includes as a C++ header.
{ lib
, clangStdenv
, fetchurl
, perl
, python3
, ruby
, bison
, cmake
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
    bash ${../tools/webkit/gen-shader-header.sh} ${lumonGlassSksl} Source/WebCore/platform/graphics/skia/LumonGlassShader.h
  '';

  nativeBuildInputs = [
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
  ];

  # Debian builds with the same flags apart from this: the optimiser setting of nixpkgs' clang wrapper is enough.
  requiredSystemFeatures = [ "big-parallel" ];

  meta = {
    description = "WPE WebKit 2.54 with the lumon-glass backdrop filter, reduced to what lumon-shell needs";
    homepage = "https://wpewebkit.org/";
    license = lib.licenses.bsd2;
    platforms = [ "aarch64-linux" ];
  };
})
