# CoreELEC's prebuilt Amlogic hardware video codec libraries (libamcodec, libamadec, libamavutils).
# Loaded at run time via dlopen by crates/aml.
{ lib
, stdenv
, fetchurl
, autoPatchelfHook
, alsa-lib
}:

let
  rev = "d28bf07facc8727de52ba1f70c1362f9e19adc25";
in
stdenv.mkDerivation {
  pname = "libamcodec";
  version = "0-unstable-${builtins.substring 0 8 rev}";

  src = fetchurl {
    url = "https://sources.coreelec.org/libamcodec-aarch64-${rev}.tar.xz";
    sha256 = "53134b39125ac5c3d4338cde57c6ec444154628fe17dc1a808a98ef171b2914e";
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
