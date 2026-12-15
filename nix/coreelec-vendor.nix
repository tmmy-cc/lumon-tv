# Fetches Amlogic Mali r44p0 userspace libraries (from CoreELEC/opengl-meson) and
# Broadcom/WLAN firmware (from CoreELEC/brcmfmac_sdio-firmware-aml and LibreELEC/wlan-firmware)
# directly, without downloading a full CoreELEC release image.
{ lib
, stdenv
, gnutar
, gzip
}:

let
  openglMesonSrc = builtins.fetchurl {
    url = "https://github.com/CoreELEC/opengl-meson/archive/36e20d54ecc1995441b345e64436c19ded00c52c.tar.gz";
    sha256 = "sha256-YwRIHZmdJKVkGvs5ZIAEMbuTBP5Nb6Y7pQH+wuawm0U=";
  };

  brcmfmacFirmwareSrc = builtins.fetchurl {
    url = "https://github.com/CoreELEC/brcmfmac_sdio-firmware-aml/archive/6470abe10f2f1f2623914ee19dde5f22201b2231.tar.gz";
    sha256 = "sha256-XpZ0YI8jYgXIu9fBCD58/zW86QIYY3gmMTss2T496jo=";
  };

  wlanFirmwareSrc = builtins.fetchurl {
    url = "https://github.com/LibreELEC/wlan-firmware/archive/c0ad2587a8037ca430fd887602bd739d769fdbc5.tar.gz";
    sha256 = "sha256-zQGaIJ8d0MdsqpzzgiMehu8H5ESP88gbPR12tr3mymc=";
  };

  maliCsfFw = builtins.fetchurl {
    name = "mali_csffw.bin";
    url = "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/arm/mali/arch10.8/mali_csffw.bin?id=20261124";
    sha256 = "sha256-onhH6hH477MTY0DDuoqrQTriUUXutKf2T/Xt2CmiQFs=";
  };
in
stdenv.mkDerivation {
  pname = "coreelec-vendor";
  version = "r54p1-36e20d5";

  dontUnpack = true;
  nativeBuildInputs = [ gnutar gzip ];

  installPhase = ''
    runHook preInstall
    work=$(mktemp -d)
    mkdir -p "$out/lib" "$out/firmware" "$work/mali" "$work/brcm" "$work/wlan"

    tar -xzf ${openglMesonSrc} -C "$work/mali" --strip-components=1
    cp -p "$work/mali/lib/arm64/gondul/r54p1/wayland/drm/libMali_dmaheap.so" "$out/lib/libMali.gondul.g12b.so"
    cp -p "$work/mali/lib/arm64/gondul/r54p1/wayland/drm/libMali_r1p0_dmaheap.so" "$out/lib/libMali.gondul.so"
    cp -p "$work/mali/lib/arm64/dvalin/r54p1/wayland/drm/libMali_dmaheap.so" "$out/lib/libMali.dvalin.so"
    cp -p "$work/mali/lib/arm64/valhall/r54p1/wayland/drm/libMali_dmaheap.so" "$out/lib/libMali.valhall.g57.so"
    cp -p "$work/mali/lib/arm64/valhall/r54p1/wayland/drm/libMali_dmaheap.so" "$out/lib/libMali.valhall.g310.so"

    tar -xzf ${wlanFirmwareSrc} -C "$work/wlan" --strip-components=1
    cp -a "$work/wlan/firmware/." "$out/firmware/"

    tar -xzf ${brcmfmacFirmwareSrc} -C "$work/brcm" --strip-components=1
    cp -a "$work/brcm/firmware/." "$out/firmware/"

    cp -p ${maliCsfFw} "$out/firmware/mali_csffw.bin"
    mkdir -p "$out/firmware/arm/mali/arch10.8"
    ln -s ../../../mali_csffw.bin "$out/firmware/arm/mali/arch10.8/mali_csffw.bin"

    runHook postInstall
  '';

  meta = {
    description = "Amlogic Mali r44p0 userspace libraries and wireless firmware";
    license = lib.licenses.unfree;
    platforms = [ "aarch64-linux" ];
  };
}
