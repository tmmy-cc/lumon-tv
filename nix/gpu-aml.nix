# CoreELEC out-of-tree Mali GPU kernel modules (bifrost, valhall-jm, valhall-csf) for Amlogic SoCs.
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
  rev = "8deb0c1665bfc20fb97e43650510edf3d86b0c00";
in
llvmPackages.stdenv.mkDerivation {
  pname = "gpu-aml";
  version = "r44p0-${builtins.substring 0 7 rev}";

  src = builtins.fetchurl {
    url = "https://github.com/CoreELEC/gpu-aml/archive/${rev}.tar.gz";
    sha256 = "sha256-KI96wmwN04Pq8YnZ+VXBDO5U0qU1rmZFzgyVGQ3y10A=";
  };

  hardeningDisable = [ "all" ];
  dontStrip = true;
  dontFixup = true;

  nativeBuildInputs = [
    bc
    bison
    flex
    llvmPackages.lld
    llvmPackages.llvm
    perl
    python3
  ];

  buildPhase = ''
    runHook preBuild
    kver=$(cat ${kernel.dev}/kernel-release)
    mkdir -p "$out/lib/modules/$kver/extra/midgard"

    for spec in \
      "bifrost/r44p0:n:n:" \
      "valhall/r44p0:y:n:jm" \
      "valhall/r44p0:y:y:csf"
    do
      IFS=':' read -r driver_version devfreq csf front_end <<< "$spec"
      arch_name=''${driver_version%%/*}
      dir="$PWD/$driver_version/kernel/drivers/gpu/arm"

      make ARCH=arm64 LLVM=1 -C "$dir" KERNEL_SRC=${kernel.dev}/build clean

      if [ -n "$front_end" ]; then
        sed -i "s|.compatible = \"arm,mali-''${arch_name}.*\"|.compatible = \"arm,mali-''${arch_name}-''${front_end}\"|" \
          "$dir/midgard/mali_kbase_core_linux.c"
      fi

      make ARCH=arm64 LLVM=1 \
        CC=${llvmPackages.clang-unwrapped}/bin/clang \
        LD=${llvmPackages.lld}/bin/ld.lld \
        HOSTCC=clang HOSTLD=ld.lld \
        -j"$NIX_BUILD_CORES" \
        -C "$dir" \
        KERNEL_SRC=${kernel.dev}/build \
        "CONFIG_MALI_DEVFREQ=$devfreq" \
        "CONFIG_MALI_CSF_SUPPORT=$csf" \
        KCFLAGS=" -DCONFIG_MALI_LOW_MEM=0"

      if [ -n "$front_end" ]; then
        mod_name="mali_kbase_''${arch_name}_''${front_end}.ko"
      else
        mod_name="mali_kbase_''${arch_name}.ko"
      fi
      cp "$dir/midgard/mali_kbase.ko" "$out/lib/modules/$kver/extra/midgard/$mod_name"
      llvm-strip --strip-debug "$out/lib/modules/$kver/extra/midgard/$mod_name"
    done
    runHook postBuild
  '';

  dontInstall = true;

  meta = {
    description = "Mali GPU kernel modules (Bifrost and Valhall) for Amlogic SoCs";
    license = lib.licenses.gpl2Only;
    platforms = [ "aarch64-linux" ];
  };
}
