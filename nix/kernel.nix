# Linux 6.12 kernel for Amlogic boxes (the linux-amlogic and common_drivers trees with the vendor drivers) built with Clang/LLD.
# Produces:
#   - out: Image.lzo, Image, in-tree modules, and all Amlogic device trees (*.dtb)
#   - dev: prepared kbuild tree + Module.symvers for out-of-tree modules (media_modules-aml, gpu-aml, vframe_dmabuf, dovi)
{ lib
, llvmPackages
, bc
, bison
, cpio
, elfutils
, flex
, kmod
, lzop
, openssl
, pahole
, perl
, pkg-config
, python3
, rsync
}:

let
  linuxRev = "9f983221184cffbdfe82e05a2136861aebf76bda";
  commonDriversRev = "6a7114ed56a9e2a83c9721781a429bdc51d7676d";
  coreelecRev = "e149abb212b7d3d49b0e1363ea6cef6504dd1b06";

  linuxSrc = builtins.fetchurl {
    url = "https://github.com/CoreELEC/linux-amlogic/archive/${linuxRev}.tar.gz";
    sha256 = "sha256-/jxKNL7f5X2XFD38J0B8hp7++lyBHXtfPej0ozLamE4=";
  };

  commonDriversSrc = builtins.fetchurl {
    url = "https://github.com/CoreELEC/common_drivers/archive/${commonDriversRev}.tar.gz";
    sha256 = "sha256-GzhUDof+KSVz33ZcwBDOZfzkQtc3X984enHqnM/uOUQ=";
  };

  kernelConfig = builtins.fetchurl {
    url = "https://raw.githubusercontent.com/CoreELEC/CoreELEC/${coreelecRev}/projects/Amlogic-ce/devices/Amlogic-no/linux/linux.aarch64.conf";
    sha256 = "sha256-zzUGqi9R5XoUKY19jDrkjvV8yMYht6SZ59VuLqgcQjQ=";
  };
in
llvmPackages.stdenv.mkDerivation {
  pname = "lumon-amlogic-kernel";
  version = "6.12.69";

  outputs = [ "out" "dev" ];

  dontUnpack = true;
  hardeningDisable = [ "all" ];
  dontStrip = true;
  dontFixup = true;

  nativeBuildInputs = [
    bc
    bison
    cpio
    elfutils
    flex
    kmod
    llvmPackages.lld
    llvmPackages.llvm
    lzop
    openssl
    pahole
    perl
    pkg-config
    python3
    rsync
  ];

  configurePhase = ''
    runHook preConfigure
    mkdir -p build/common_drivers
    tar -xzf ${linuxSrc} -C build --strip-components=1
    tar -xzf ${commonDriversSrc} -C build/common_drivers --strip-components=1
    cd build

    # Pin SCM version strings identically to CoreELEC.
    touch .scmversion
    printf '%s\n' "${commonDriversRev}" > common_drivers/.scmversion

    cp ${kernelConfig} .config
    sed -i 's|@DISTRONAME@|CoreELEC|g' .config

    # CoreELEC post_patch Makefile adjustments for Clang/LLD.
    sed -e 's|^KBUILD_CFLAGS += $(call cc-option,-Wimplicit-fallthrough,).*||' \
        -e 's|^KBUILD_CFLAGS   := \(.*\)|KBUILD_CFLAGS   := -Wno-format -Wno-unused-function -Wno-misleading-indentation \1|' \
        -e 's|^KBUILD_LDFLAGS :=|KBUILD_LDFLAGS := $(call ld-option,--no-warn-rwx-segments)|' \
        -i Makefile
    sed -i 's|-z norelro||' arch/arm64/Makefile

    # Empty BL30 GPIO table (generated from CoreELEC's bl30 package in full CoreELEC builds).
    cat > common_drivers/drivers/bootloader/gpio_data.h <<'EOF'
typedef struct bl30_gpio { char *name; uint32_t number; } bl30_gpio_t;
typedef struct bl30_gpios_soc { enum meson_cpuid_type_e cpuid; bl30_gpio_t gpio[256]; } bl30_gpios_soc_t;
bl30_gpios_soc_t bl30_gpios[] = {};
EOF

    # Patch script shebangs so kbuild helper scripts run inside the Nix sandbox.
    patchShebangs scripts common_drivers/scripts

    # Build overlayfs in-tree for stage-1 rootfs and disable Clang CFI so out-of-tree
    # modules build cleanly with standard kbuild without proprietary CFI type headers.
    chmod +x scripts/config
    ./scripts/config --enable OVERLAY_FS
    ./scripts/config --enable SQUASHFS_ZSTD
    ./scripts/config --disable CFI_CLANG
    ./scripts/config --disable CFI_PERMISSIVE

    make ARCH=arm64 LLVM=1 \
      CC=${llvmPackages.clang-unwrapped}/bin/clang \
      LD=${llvmPackages.lld}/bin/ld.lld \
      HOSTCC=clang HOSTLD=ld.lld olddefconfig
    runHook postConfigure
  '';

  buildPhase = ''
    runHook preBuild
    make ARCH=arm64 LLVM=1 \
      CC=${llvmPackages.clang-unwrapped}/bin/clang \
      LD=${llvmPackages.lld}/bin/ld.lld \
      HOSTCC=clang HOSTLD=ld.lld \
      -j"$NIX_BUILD_CORES" Image.lzo dtbs modules
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall
    kver=$(make -s ARCH=arm64 LLVM=1 CC=${llvmPackages.clang-unwrapped}/bin/clang kernelrelease)
    mkdir -p "$out/device_trees" "$dev/lib/modules/$kver/build"

    cp arch/arm64/boot/Image.lzo "$out/Image.lzo"
    cp arch/arm64/boot/Image "$out/Image"
    cp System.map .config Module.symvers "$out/"
    printf '%s\n' "$kver" > "$out/kernel-release"

    make ARCH=arm64 LLVM=1 CC=${llvmPackages.clang-unwrapped}/bin/clang INSTALL_MOD_PATH="$out" INSTALL_MOD_STRIP=1 DEPMOD=true modules_install
    rm -f "$out/lib/modules/$kver/build" "$out/lib/modules/$kver/source"

    # Collect all Amlogic DTBs (including CoreELEC sub-directories).
    find common_drivers/arch/arm64/boot/dts/amlogic -name '*.dtb' -exec cp {} "$out/device_trees/" \;

    # Populate kbuild tree in $dev for out-of-tree module builds.
    bdir="$dev/lib/modules/$kver/build"
    cp -a Makefile Kconfig .config Module.symvers System.map "$bdir/"
    cp -a include scripts "$bdir/"
    mkdir -p "$bdir/arch/arm64/kernel"
    cp -a arch/arm64/Makefile arch/arm64/include "$bdir/arch/arm64/"
    [ -f arch/arm64/kernel/module.lds ] && cp -a arch/arm64/kernel/module.lds "$bdir/arch/arm64/kernel/"
    if [ -d arch/arm64/tools ]; then
      cp -a arch/arm64/tools "$bdir/arch/arm64/"
    fi
    mkdir -p "$bdir/drivers/devfreq"
    cp -a drivers/devfreq/governor.h "$bdir/drivers/devfreq/"
    mkdir -p "$bdir/common_drivers"
    for p in Makefile Kconfig include scripts; do
      [ -e "common_drivers/$p" ] && cp -a "common_drivers/$p" "$bdir/common_drivers/"
    done
    [ -d tools/include ] && mkdir -p "$bdir/tools" && cp -a tools/include "$bdir/tools/"

    ln -s "lib/modules/$kver/build" "$dev/build"
    printf '%s\n' "$kver" > "$dev/kernel-release"
    runHook postInstall
  '';

  meta = {
    description = "CoreELEC Amlogic-no Linux 5.15.196 kernel and kbuild development tree";
    license = lib.licenses.gpl2Only;
    platforms = [ "aarch64-linux" ];
  };
}
