# Builds vframe_dmabuf.ko (read-only DMA-BUF video frame exporter for live glass-over-video)
# against the Nix-built CoreELEC Amlogic 5.15 kernel.
{ lib
, llvmPackages
, kernel
}:

llvmPackages.stdenv.mkDerivation {
  pname = "vframe-dmabuf";
  version = "0.1.0";

  src = lib.fileset.toSource {
    root = ../tools/kernel/dmabuf;
    fileset = lib.fileset.unions [
      ../tools/kernel/dmabuf/Kbuild
      ../tools/kernel/dmabuf/vframe_dmabuf.c
      ../tools/kernel/dmabuf/vframe_dmabuf.h
    ];
  };

  hardeningDisable = [ "all" ];
  dontStrip = true;
  dontFixup = true;

  nativeBuildInputs = [
    llvmPackages.lld
    llvmPackages.llvm
  ];

  buildPhase = ''
    runHook preBuild
    make ARCH=arm64 LLVM=1 \
      CC=${llvmPackages.clang-unwrapped}/bin/clang \
      LD=${llvmPackages.lld}/bin/ld.lld \
      HOSTCC=clang HOSTLD=ld.lld \
      -j"$NIX_BUILD_CORES" \
      -C ${kernel.dev}/build M="$PWD" modules
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall
    kver=$(cat ${kernel.dev}/kernel-release)
    mkdir -p "$out/lib/modules/$kver/extra"
    cp vframe_dmabuf.ko "$out/lib/modules/$kver/extra/vframe_dmabuf.ko"
    llvm-strip --strip-debug "$out/lib/modules/$kver/extra/vframe_dmabuf.ko"
    cp "$out/lib/modules/$kver/extra/vframe_dmabuf.ko" "$out/vframe_dmabuf.ko"
    runHook postInstall
  '';

  meta = {
    description = "Amlogic video frame DMA-BUF exporter kernel module for Lumon TV";
    license = lib.licenses.gpl2Only;
    platforms = [ "aarch64-linux" ];
  };
}
