# CoreELEC out-of-tree Amlogic Wi-Fi, Bluetooth and VFD kernel modules built against kernel.dev.
{ lib
, llvmPackages
, kernel
, bc
, bison
, flex
, perl
, python3
}:

let
  kmake = ''make ARCH=arm64 LLVM=1 CC=${llvmPackages.clang-unwrapped}/bin/clang LD=${llvmPackages.lld}/bin/ld.lld HOSTCC=clang HOSTLD=ld.lld -j"$NIX_BUILD_CORES"'';

  commonNativeBuildInputs = [
    bc
    bison
    flex
    llvmPackages.lld
    llvmPackages.llvm
    perl
    python3
  ];

  mkDriver = { pname, version, url, sha256, outputs ? [ "out" ], patches ? [ ], buildPhase, installPhase, postUnpack ? "" }:
    llvmPackages.stdenv.mkDerivation {
      inherit pname version outputs patches buildPhase installPhase postUnpack;
      src = builtins.fetchurl { inherit url sha256; };
      hardeningDisable = [ "all" ];
      dontStrip = true;
      dontFixup = true;
      nativeBuildInputs = commonNativeBuildInputs;
      meta = {
        license = lib.licenses.gpl2Only;
        platforms = [ "aarch64-linux" ];
      };
    };

  w1-aml = mkDriver {
    pname = "w1-aml";
    version = "fc5417f";
    url = "https://github.com/CoreELEC/w1-aml/archive/fc5417f19706f85bccb125c1f951c787cf9362f5.tar.gz";
    sha256 = "sha256-R5ItWWBUFwtgqYxbTyP3PwW8rqICG1hx2evsrqgb9bU=";
    outputs = [ "out" "dev" ];
    buildPhase = ''
      runHook preBuild
      ${kmake} -C ${kernel.dev}/build M="$PWD/project_w1/vmac" modules
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      kver=$(cat ${kernel.dev}/kernel-release)
      mkdir -p "$out/lib/modules/$kver/extra/aml" "$out/lib/firmware/aml" "$dev"
      find project_w1/vmac -name '*.ko' -exec cp {} "$out/lib/modules/$kver/extra/aml/" \;
      llvm-strip --strip-debug "$out/lib/modules/$kver/extra/aml/"*.ko
      cp project_w1/vmac/aml_wifi*.txt "$out/lib/firmware/aml/"
      cp project_w1/vmac/Module.symvers "$dev/Module.symvers"
      runHook postInstall
    '';
  };

  w2-aml = mkDriver {
    pname = "w2-aml";
    version = "971d459";
    url = "https://github.com/CoreELEC/w2-aml/archive/971d459af3009c984618ac01b17f3eb9a367fce0.tar.gz";
    sha256 = "sha256-c3spn6kjkKVl4nU/jrPNkiZKDe4ZTacEiyzJS1+eAvM=";
    outputs = [ "out" "dev" ];
    buildPhase = ''
      runHook preBuild
      patchShebangs .
      ${kmake} -C ${kernel.dev}/build M="$PWD/aml_drv" CONFIG_ANDROID_GKI=y modules
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      kver=$(cat ${kernel.dev}/kernel-release)
      mkdir -p "$out/lib/modules/$kver/extra/aml" "$out/lib/firmware/aml" "$dev"
      find aml_drv -name '*.ko' -exec cp {} "$out/lib/modules/$kver/extra/aml/" \;
      llvm-strip --strip-debug "$out/lib/modules/$kver/extra/aml/"*.ko
      cp common/aml_w2_*.txt common/wifi_w2_fw_sdio.bin common/wifi_w2_fw_usb.bin common/wifi_w2_fw_pcie.bin "$out/lib/firmware/aml/"
      cp aml_drv/Module.symvers "$dev/Module.symvers"
      runHook postInstall
    '';
  };

  aml-bt = mkDriver {
    pname = "aml-bt";
    version = "4673a72";
    url = "https://github.com/CoreELEC/aml_bt/archive/4673a7293cf78fed7cc5c0f7d0378a513dd0e70d.tar.gz";
    sha256 = "sha256-k4V95d2zsfcEr6lcAo1ZMgP5wKDsLDw/mlIl6Ut5cEA=";
    buildPhase = ''
      runHook preBuild
      ${kmake} -C "$PWD/aml_bt/sdio_driver_bt" \
        M="$PWD/aml_bt/sdio_driver_bt" \
        KERNEL_SRC=${kernel.dev}/build \
        EXTRA_SYMBOLS_PATH=${w1-aml.dev}/Module.symvers
      ${kmake} -C "$PWD/aml_bt/w2" \
        M="$PWD/aml_bt/w2" \
        KERNEL_SRC=${kernel.dev}/build \
        EXTRA_SYMBOLS_USB_PATH=${w2-aml.dev}/Module.symvers
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      kver=$(cat ${kernel.dev}/kernel-release)
      mkdir -p "$out/lib/modules/$kver/extra/aml" "$out/lib/firmware/aml"
      find aml_bt -name '*.ko' -exec cp {} "$out/lib/modules/$kver/extra/aml/" \;
      llvm-strip --strip-debug "$out/lib/modules/$kver/extra/aml/"*.ko
      cp aml_bt/aml_hciattach/aml_bt.conf aml_bt/firmware/w1_bt_fw_*.bin aml_bt/firmware/w2_bt_fw_*.bin "$out/lib/firmware/aml/"
      runHook postInstall
    '';
  };

  ap6xxx-aml = mkDriver {
    pname = "ap6xxx-aml";
    version = "da65379";
    url = "https://github.com/CoreELEC/ap6xxx-aml/archive/da653798b48dd14a65c5fb4f345ec972c9538e2a.tar.gz";
    sha256 = "sha256-4LA5as1oYZIzzU311k9QwkF0Eizwd43n5tImo+8oG/s=";
    buildPhase = ''
      runHook preBuild
      dir="$PWD/bcmdhd.101.10.591.x"
      sed -i 's|$(CROSS_COMPILE)strip|llvm-strip|g' "$dir/Makefile"
      ${kmake} -C "$dir" M="$dir" PWD="$dir" KERNEL_SRC=${kernel.dev}/build \
        CONFIG_BCMDHD_DISABLE_WOWLAN=y CONFIG_BCMDHD_SDIO=y CONFIG_ANDROID_14=y bcmdhd_sdio
      ${kmake} -C "$dir" M="$dir" PWD="$dir" KERNEL_SRC=${kernel.dev}/build \
        CONFIG_BCMDHD_DISABLE_WOWLAN=y CONFIG_BCMDHD_PCIE=y CONFIG_ANDROID_14=y bcmdhd_pcie
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      kver=$(cat ${kernel.dev}/kernel-release)
      mkdir -p "$out/lib/modules/$kver/extra/ap6xxx-aml"
      cp bcmdhd.101.10.591.x/*.ko "$out/lib/modules/$kver/extra/ap6xxx-aml/"
      llvm-strip --strip-debug "$out/lib/modules/$kver/extra/ap6xxx-aml/"*.ko
      runHook postInstall
    '';
  };

  rtl8852bs-aml = mkDriver {
    pname = "rtl8852bs-aml";
    version = "40dc732";
    url = "https://github.com/CoreELEC/RTL8852BS-aml/archive/40dc73293ded42d373677262d6a904ff6f1efa2d.tar.gz";
    sha256 = "sha256-nUxdXJu0Vtx7/6SA7rU5XaaTJXQym1qY9XWvQ8afYOE=";
    buildPhase = ''
      runHook preBuild
      sed -i 's|$(CROSS_COMPILE)strip|llvm-strip|g' Makefile
      ${kmake} -C "$PWD" M="$PWD" KSRC=${kernel.dev}/build \
        CONFIG_POWER_SAVE=n CONFIG_RTW_DEBUG=n modules
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      kver=$(cat ${kernel.dev}/kernel-release)
      mkdir -p "$out/lib/modules/$kver/extra/RTL8852BS-aml"
      find . -name '*.ko' -exec cp {} "$out/lib/modules/$kver/extra/RTL8852BS-aml/" \;
      llvm-strip --strip-debug "$out/lib/modules/$kver/extra/RTL8852BS-aml/"*.ko
      runHook postInstall
    '';
  };

  rtl8852be-aml = mkDriver {
    pname = "rtl8852be-aml";
    version = "dc8376a";
    url = "https://github.com/CoreELEC/RTL8852BE-aml/archive/dc8376a7d0340b9a1d67d5c905c3ff066713ca06.tar.gz";
    sha256 = "sha256-LBrpvH7IvoJYi+YpLWNJbRY/etIvNVUunCHUM9HHu/E=";
    buildPhase = ''
      runHook preBuild
      export USER_EXTRA_CFLAGS="-D__ANDROID_COMMON_KERNEL__"
      ${kmake} -C "$PWD/rtl8852BE" M="$PWD/rtl8852BE" KSRC=${kernel.dev}/build \
        OUT_DIR= CONFIG_RTKM=m CONFIG_SDIO_HCI=n CONFIG_PCI_HCI=y \
        CONFIG_POWER_SAVE=n CONFIG_RTW_DEBUG=y CONFIG_RTW_LOG_LEVEL=3 CONFIG_RTW_PHL_LOG_LEVEL=3 modules
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      kver=$(cat ${kernel.dev}/kernel-release)
      mkdir -p "$out/lib/modules/$kver/extra/RTL8852BE-aml"
      find rtl8852BE -name '*.ko' -exec cp {} "$out/lib/modules/$kver/extra/RTL8852BE-aml/" \;
      llvm-strip --strip-debug "$out/lib/modules/$kver/extra/RTL8852BE-aml/"*.ko
      runHook postInstall
    '';
  };

  openvfd-driver = mkDriver {
    pname = "openvfd-driver";
    version = "775bdf8";
    url = "https://github.com/arthur-liberman/linux_openvfd/archive/775bdf8c0f6e959a6e9de043ee6838fe947994c6.tar.gz";
    sha256 = "sha256-JPioo2rgPQ4hKvhEXdNHYwUvv37Yg8FlDnA4Zhj1dek=";
    buildPhase = ''
      runHook preBuild
      ${kmake} -C ${kernel.dev}/build M="$PWD/driver" modules
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      kver=$(cat ${kernel.dev}/kernel-release)
      mkdir -p "$out/lib/modules/$kver/extra/openvfd-driver"
      find driver -name '*.ko' -exec cp {} "$out/lib/modules/$kver/extra/openvfd-driver/" \;
      llvm-strip --strip-debug "$out/lib/modules/$kver/extra/openvfd-driver/"*.ko
      runHook postInstall
    '';
  };
in
{
  inherit w1-aml w2-aml aml-bt ap6xxx-aml rtl8852bs-aml rtl8852be-aml openvfd-driver;
  all = [
    w1-aml
    w2-aml
    aml-bt
    ap6xxx-aml
    rtl8852bs-aml
    rtl8852be-aml
    openvfd-driver
  ];
}
