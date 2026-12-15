# CoreELEC's prebuilt Amlogic hardware video codec libraries (libamcodec, libamadec, libamavutils).
# Loaded at run time via dlopen by crates/aml.
{ lib
, stdenv
, fetchurl
, autoPatchelfHook
, alsa-lib
}:

let
  rev = "80965d59e961e84ad9c0b30da743ca4d5a307185";
in
stdenv.mkDerivation {
  pname = "libamcodec";
  version = "0-unstable-${builtins.substring 0 8 rev}";

  src = fetchurl {
    url = "https://sources.coreelec.org/libamcodec-aarch64-${rev}.tar.xz";
    sha256 = "sha256-qEXtGf6M08Fh2/V2Yeo14LHnc5Q91p8dzhWTvGYzAig=";
  };

  nativeBuildInputs = [ autoPatchelfHook ];
  buildInputs = [
    alsa-lib
    stdenv.cc.cc.lib
  ];

  installPhase = ''
    runHook preInstall
    mkdir -p $out/lib
    cp -a usr/lib/libam*.so* $out/lib/
    runHook postInstall
  '';

  meta = {
    description = "Amlogic vendor hardware video codec libraries from CoreELEC";
    license = lib.licenses.unfree;
    platforms = [ "aarch64-linux" ];
  };
}
