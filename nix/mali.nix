# Mali userspace driver (EGL, GLESv2, GBM) for a given Amlogic GPU family, extracted from CoreELEC.
{ lib
, stdenv
, autoPatchelfHook
, coreelecVendor
, libdrm
, wayland
, gpu ? "valhall-g310"
}:

let
  libNames = {
    dvalin = "libMali.dvalin.so";
    gondul-g12b = "libMali.gondul.g12b.so";
    gondul = "libMali.gondul.so";
    valhall-g57 = "libMali.valhall.g57.so";
    valhall-g310 = "libMali.valhall.g310.so";
  };
  libFile = libNames.${gpu};
in
stdenv.mkDerivation {
  pname = "mali-${gpu}";
  version = coreelecVendor.version;

  dontUnpack = true;
  nativeBuildInputs = [ autoPatchelfHook ];
  buildInputs = [ libdrm wayland stdenv.cc.cc.lib ];

  installPhase = ''
    runHook preInstall
    install -Dm755 ${coreelecVendor}/lib/${libFile} $out/lib/libMali.so
    for name in libEGL.so.1 libGLESv2.so.2 libgbm.so.1 libEGL.so libGLESv2.so libgbm.so; do
      ln -s libMali.so $out/lib/$name
    done
    runHook postInstall
  '';

  meta = {
    description = "Mali (${gpu}) userspace driver for Amlogic devices from CoreELEC";
    license = lib.licenses.unfree;
    platforms = [ "aarch64-linux" ];
  };
}
