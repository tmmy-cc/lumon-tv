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
    version = "f013071";
    url = "https://github.com/CoreELEC/ap6xxx-aml/archive/f0130717e2cdfc0d339a10e5b430ef15ee6b0c29.tar.gz";
    sha256 = "sha256-UMsv4OkcxANR/oEmQhevQGfvEPfRvXf9krhbdSr8U7s=";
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
    version = "70ef4dc";
    url = "https://github.com/CoreELEC/RTL8852BS-aml/archive/70ef4dc94bb4c3eadcbad2a0e5e6c13b7fea30c9.tar.gz";
    sha256 = "sha256-Jyl1j7s+gc45SDFykN/dE+OabU4vNCWvpt7uJfahFiI=";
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
    version = "a56631b";
    url = "https://github.com/CoreELEC/RTL8852BE-aml/archive/a56631b22088c3f2fa2756f74517391c68cf102a.tar.gz";
    sha256 = "sha256-W0NMvuGiHLlVKaiXqdswp8zZ6YpVI9t9xeYj4MxHC04=";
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

  rtl8723ds-aml = mkDriver {
    pname = "rtl8723ds-aml";
    version = "75b11e9";
    url = "https://github.com/lwfinger/rtl8723ds/archive/75b11e99be6cc02cea6a00310633b191de962098.tar.gz";
    sha256 = "sha256-kzJPEuQV4T97TJNZ3PgjH7Skp7RZoBUEgov+HuIgUCo=";
    patches = [
      (builtins.fetchurl {
        url = "https://raw.githubusercontent.com/CoreELEC/CoreELEC/62b6b20120b06153d5b49fac1f4e95cbd7c0fd50/projects/Amlogic-ce/packages/linux-drivers/amlogic/RTL8723DS-aml/patches/0001-Fix-for-Amlogic-kernel-5.15.119.patch";
        sha256 = "sha256-qlRAXjCyLec6eXFqhOYy4juyIsKwIYk/Q3lSnmT64uI=";
      })
    ];
    postUnpack = ''
      sed -i 's/#define DEFAULT_RANDOM_MACADDR.*/#define DEFAULT_RANDOM_MACADDR 0/g' */core/rtw_ieee80211.c
    '';
    buildPhase = ''
      runHook preBuild
      ${kmake} -C "$PWD" M="$PWD" KSRC=${kernel.dev}/build modules
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      kver=$(cat ${kernel.dev}/kernel-release)
      mkdir -p "$out/lib/modules/$kver/extra/RTL8723DS-aml"
      find . -name '*.ko' -exec cp {} "$out/lib/modules/$kver/extra/RTL8723DS-aml/" \;
      llvm-strip --strip-debug "$out/lib/modules/$kver/extra/RTL8723DS-aml/"*.ko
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
  inherit w1-aml w2-aml aml-bt ap6xxx-aml rtl8852bs-aml rtl8852be-aml rtl8723ds-aml openvfd-driver;
  all = [
    w1-aml
    w2-aml
    aml-bt
    ap6xxx-aml
    rtl8852bs-aml
    rtl8852be-aml
    rtl8723ds-aml
    openvfd-driver
  ];
}
