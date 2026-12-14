# Extracts Amlogic vendor boot artifacts (kernel, all device trees, kernel modules/firmware, and
# all Mali GPU userspace drivers) from the official public CoreELEC Amlogic-no release tarball.
{ lib
, stdenv
, fetchurl
, squashfsTools
, gnutar
, gzip
}:

let
  release = "22.0-Piers_rc2";
  prefix = "CoreELEC-Amlogic-no.aarch64-${release}";
in
stdenv.mkDerivation {
  pname = "coreelec-vendor";
  version = release;

  src = fetchurl {
    url = "https://github.com/CoreELEC/CoreELEC/releases/download/${release}/${prefix}.tar";
    hash = "sha256-yr+Ir6KbEG+ETRRRDxopI5A0yBcbtfN8rT9K+qYgBFo=";
  };

  dontUnpack = true;
  nativeBuildInputs = [ squashfsTools gnutar gzip ];

  installPhase = ''
    runHook preInstall
    work=$(mktemp -d)
    mkdir -p "$out/device_trees" "$out/lib"

    tar -xf "$src" -C "$work" \
      "${prefix}/target/KERNEL" \
      "${prefix}/target/SYSTEM" \
      "${prefix}/3rdparty/bootloader/device_trees"

    cp "$work/${prefix}/target/KERNEL" "$out/kernel.img"
    cp "$work/${prefix}/3rdparty/bootloader/device_trees/"*.dtb "$out/device_trees/"

    unsquashfs -d "$work/sqsh" -no-progress "$work/${prefix}/target/SYSTEM" \
      usr/lib/kernel-overlays/base/lib/modules \
      usr/lib/kernel-overlays/base/lib/firmware \
      usr/lib/libMali.dvalin.so \
      usr/lib/libMali.gondul.g12b.so \
      usr/lib/libMali.gondul.so \
      usr/lib/libMali.valhall.g57.so \
      usr/lib/libMali.valhall.g310.so

    cp "$work/sqsh/usr/lib/libMali."*.so "$out/lib/"
    tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
      -C "$work/sqsh/usr/lib/kernel-overlays/base" -czf "$out/modules-firmware.tar.gz" \
      lib/modules lib/firmware

    runHook postInstall
  '';

  meta = {
    description = "Amlogic kernel, device trees, modules, firmware and Mali GPU libraries from CoreELEC";
    license = lib.licenses.unfree;
    platforms = [ "aarch64-linux" ];
  };
}
