# Extracts Amlogic S7D vendor boot artifacts (kernel, DTB, kernel modules/firmware, and Mali-G310
# userspace) directly from the official public CoreELEC Amlogic-no release tarball on GitHub.
{ lib
, stdenv
, fetchurl
, squashfsTools
, gnutar
, gzip
, dtbName ? "s7d_s905x5m_xiaomi_3rd_gen.dtb"
}:

let
  release = "22.0-Piers_rc2";
  prefix = "CoreELEC-Amlogic-no.aarch64-${release}";
in
stdenv.mkDerivation {
  pname = "coreelec-s7d-vendor";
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
    mkdir -p "$out"

    tar -xf "$src" -C "$work" \
      "${prefix}/target/KERNEL" \
      "${prefix}/target/SYSTEM" \
      "${prefix}/3rdparty/bootloader/device_trees/${dtbName}"

    cp "$work/${prefix}/target/KERNEL" "$out/kernel.img"
    cp "$work/${prefix}/3rdparty/bootloader/device_trees/${dtbName}" "$out/dtb.img"

    unsquashfs -d "$work/sqsh" -no-progress "$work/${prefix}/target/SYSTEM" \
      usr/lib/kernel-overlays/base/lib/modules \
      usr/lib/kernel-overlays/base/lib/firmware \
      usr/lib/libMali.valhall.g310.so

    cp "$work/sqsh/usr/lib/libMali.valhall.g310.so" "$out/libMali.valhall.g310.so"
    tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
      -C "$work/sqsh/usr/lib/kernel-overlays/base" -czf "$out/modules-firmware.tar.gz" \
      lib/modules lib/firmware

    runHook postInstall
  '';

  meta = {
    description = "Amlogic S7D vendor kernel, DTB, modules, firmware and Mali-G310 library from CoreELEC";
    license = lib.licenses.unfree;
    platforms = [ "aarch64-linux" ];
  };
}
