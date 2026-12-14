# CoreELEC out-of-tree Amlogic hardware video decoder modules (media_modules-aml).
# Produces:
#   - out: *.ko modules under lib/modules/<kver>/extra/media_modules-aml and video firmware
#   - dev: Module.symvers exporting aml_media symbols (e.g. get_cpu_type_from_media)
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
  rev = "c15aebb1ac93028d0aceadf8f35dda2204d33424";
in
llvmPackages.stdenv.mkDerivation {
  pname = "media-modules-aml";
  version = "2026-03-${builtins.substring 0 7 rev}";

  outputs = [ "out" "dev" ];

  src = builtins.fetchurl {
    url = "https://github.com/CoreELEC/media_modules-aml/archive/${rev}.tar.gz";
    sha256 = "sha256-j/rq4NIGoU1Vd/7TmFdqY2p5JIul8SuFploWEUaXzPo=";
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
    unset LDFLAGS
    make ARCH=arm64 LLVM=1 \
      CC=${llvmPackages.clang-unwrapped}/bin/clang \
      LD=${llvmPackages.lld}/bin/ld.lld \
      HOSTCC=clang HOSTLD=ld.lld \
      -j"$NIX_BUILD_CORES" \
      -C ${kernel.dev}/build M="$PWD/drivers" \
      CONFIG_AMLOGIC_MEDIA_VDEC_MPEG2_MULTI=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_MPEG4_MULTI=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_VC1=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_H264_MULTI=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_H264_MVC=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_H265=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_H266=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_VP9=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_MJPEG_MULTI=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_AVS_MULTI=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_AVS2=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_AVS3=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_AV1=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_VP9_FB=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_H265_FB=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_AV1_FB=m \
      CONFIG_AMLOGIC_MEDIA_VDEC_AVS2_FB=m \
      CONFIG_AMLOGIC_HW_DEMUX=m \
      modules
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall
    kver=$(cat ${kernel.dev}/kernel-release)
    mkdir -p "$out/lib/modules/$kver/extra/media_modules-aml" "$out/lib/firmware/video/NO_TEE" "$dev"

    find drivers -name '*.ko' -exec cp {} "$out/lib/modules/$kver/extra/media_modules-aml/" \;
    llvm-strip --strip-debug "$out/lib/modules/$kver/extra/media_modules-aml/"*.ko
    cp drivers/Module.symvers "$dev/Module.symvers"

    if [ -f firmware/NO_TEE/video_ucode.bin ]; then
      cp -r firmware/NO_TEE/video_ucode.bin "$out/lib/firmware/video/NO_TEE/"
    elif [ -f firmware/video_ucode.bin ]; then
      cp -r firmware/video_ucode.bin "$out/lib/firmware/video/NO_TEE/"
    fi
    for d in firmware/*; do
      [ -d "$d" ] && [ "$(basename "$d")" != "NO_TEE" ] && cp -r "$d" "$out/lib/firmware/video/"
    done
    runHook postInstall
  '';

  meta = {
    description = "Amlogic hardware video decoder kernel modules";
    license = lib.licenses.gpl2Only;
    platforms = [ "aarch64-linux" ];
  };
}
