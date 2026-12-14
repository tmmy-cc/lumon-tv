# lumon-shell as a Nix package: linked against the glibc of the closure and started through a wrapper that makes the libraries it
# opens by name (libWPEWebKit, glib, EGL, GLESv2, GBM, libdrm) come from the closure, the Mali library first.
{ lib
, rustPlatform
, makeWrapper
, makeFontsConf
, dejavu_fonts
, glib
, libdrm
, wpewebkit
, mali-g310
, rustSource
}:

let
  fonts = makeFontsConf { fontDirectories = [ dejavu_fonts ]; };
in
rustPlatform.buildRustPackage {
  pname = "lumon-shell";
  version = "0.1.0";
  src = rustSource;
  cargoLock = {
    lockFile = ../Cargo.lock;
    outputHashes."matroska-demuxer-0.8.1" = "sha256-xifmEUjB5+9EL7S3OE90ZUios4lBhz+BzxX5onvadm8=";
  };
  cargoBuildFlags = [ "--package" "lumon-shell" ];
  doCheck = false;
  nativeBuildInputs = [ makeWrapper ];

  # The Mali library is first: libepoxy and WebKit ask for libEGL.so.1, libGLESv2.so.2 and libgbm.so.1 by name, and the names are
  # links to the vendor library there. The same list goes into the service of a NixOS module.
  postFixup = ''
    wrapProgram $out/bin/lumon-shell \
      --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ mali-g310 wpewebkit glib libdrm ]} \
      --set FONTCONFIG_FILE ${fonts} \
      --set-default WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS 1
  '';

  meta.mainProgram = "lumon-shell";
}
