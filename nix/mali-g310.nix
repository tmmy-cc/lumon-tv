# The Mali userspace of the box: the vendor library of the Amlogic S7D (Mali G310 Valhall, r44p0) as it ships with CoreELEC. One file
# provides EGL, GLESv2 and GBM; the other names are symlinks to it, as in the Debian root filesystem of tools/wpe/build-rootfs-next.sh.
# The blob is proprietary and not fetched: add it once with
#   nix-store --add-fixed sha256 libMali.valhall.g310.so      (tools/webkit/fetch-mali.sh copies it from the box)
# It needs glibc 2.28, libdrm, libstdc++ and libwayland 0.26 (nixpkgs' wayland 1.26 has every symbol it imports).
{ lib
, stdenv
, requireFile
, autoPatchelfHook
, libdrm
, wayland
}:

stdenv.mkDerivation {
  pname = "mali-g310";
  version = "r44p0";

  src = requireFile {
    name = "libMali.valhall.g310.so";
    sha256 = "01prw2nc83v0wjszfhra8pbpshfxwqv7q7x36l2sh0pr9k53bk5v";
    message = ''
      The Mali library of the box is not distributed. Copy it from the box and add it to the store:
        scp root@coreelec.local:/usr/lib/libMali.valhall.g310.so .
        nix-store --add-fixed sha256 libMali.valhall.g310.so
    '';
  };

  dontUnpack = true;
  nativeBuildInputs = [ autoPatchelfHook ];
  buildInputs = [ libdrm wayland stdenv.cc.cc.lib ];

  installPhase = ''
    runHook preInstall
    install -Dm755 $src $out/lib/libMali.so
    for name in libEGL.so.1 libGLESv2.so.2 libgbm.so.1 libEGL.so libGLESv2.so libgbm.so; do
      ln -s libMali.so $out/lib/$name
    done
    runHook postInstall
  '';

  meta = {
    description = "Mali G310 (Valhall) userspace driver of the Amlogic S7D as shipped by CoreELEC";
    license = lib.licenses.unfree;
    platforms = [ "aarch64-linux" ];
  };
}
