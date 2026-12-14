# Native NixOS package for lumon-server, wrapped with libamcodec and ALSA in LD_LIBRARY_PATH
# and wired to the built React UI bundle.
{ lib
, rustPlatform
, makeWrapper
, alsa-lib
, libamcodec
, lumon-ui
, rustSource
}:

rustPlatform.buildRustPackage {
  pname = "lumon-server";
  version = "0.1.0";
  src = rustSource;
  cargoLock = {
    lockFile = ../Cargo.lock;
    outputHashes."matroska-demuxer-0.8.1" = "sha256-xifmEUjB5+9EL7S3OE90ZUios4lBhz+BzxX5onvadm8=";
  };
  cargoBuildFlags = [ "--package" "lumon-server" "--package" "lumon-splash" "--package" "aml" ];
  doCheck = false;

  nativeBuildInputs = [ makeWrapper ];

  postFixup = ''
    wrapProgram $out/bin/lumon-server \
      --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ libamcodec alsa-lib ]} \
      --set-default LUMON_WEB ${lumon-ui}
  '';

  meta = {
    description = "Lumon TV backend server and Amlogic hardware video player";
    mainProgram = "lumon-server";
    platforms = [ "aarch64-linux" ];
  };
}
