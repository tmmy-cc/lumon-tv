# Mali-G310 Valhall userspace driver (EGL, GLESv2, GBM) extracted from the official CoreELEC S7D release.
{ lib
, stdenv
, autoPatchelfHook
, coreelecVendor
, libdrm
, wayland
}:

stdenv.mkDerivation {
  pname = "mali-g310";
  version = coreelecVendor.version;

  dontUnpack = true;
  nativeBuildInputs = [ autoPatchelfHook ];
  buildInputs = [ libdrm wayland stdenv.cc.cc.lib ];

  installPhase = ''
    runHook preInstall
    install -Dm755 ${coreelecVendor}/libMali.valhall.g310.so $out/lib/libMali.so
    for name in libEGL.so.1 libGLESv2.so.2 libgbm.so.1 libEGL.so libGLESv2.so libgbm.so; do
      ln -s libMali.so $out/lib/$name
    done
    runHook postInstall
  '';

  meta = {
    description = "Mali-G310 (Valhall) userspace driver for Amlogic S7D from CoreELEC";
    license = lib.licenses.unfree;
    platforms = [ "aarch64-linux" ];
  };
}
