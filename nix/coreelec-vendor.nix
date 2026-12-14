# Extracts Amlogic vendor firmware and the 5 Mali GPU userspace libraries from the
# official public CoreELEC Amlogic-no release tarball.
# Kernel, device trees, and kernel modules are built from source in Nix.
{ lib
, stdenv
, fetchurl
, squashfsTools
, gnutar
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
  nativeBuildInputs = [ squashfsTools gnutar ];

  installPhase = ''
    runHook preInstall
    work=$(mktemp -d)
    mkdir -p "$out/lib"

    tar -xf "$src" -C "$work" "${prefix}/target/SYSTEM"

    unsquashfs -d "$work/sqsh" -no-progress "$work/${prefix}/target/SYSTEM" \
      usr/lib/kernel-overlays/base/lib/firmware \
      usr/lib/libMali.dvalin.so \
      usr/lib/libMali.gondul.g12b.so \
      usr/lib/libMali.gondul.so \
      usr/lib/libMali.valhall.g57.so \
      usr/lib/libMali.valhall.g310.so

    cp "$work/sqsh/usr/lib/libMali."*.so "$out/lib/"
    cp -a "$work/sqsh/usr/lib/kernel-overlays/base/lib/firmware" "$out/firmware"

    runHook postInstall
  '';

  meta = {
    description = "Amlogic firmware and Mali GPU userspace libraries from CoreELEC";
    license = lib.licenses.unfree;
    platforms = [ "aarch64-linux" ];
  };
}
