# CoreELEC OP-TEE userspace (tee-supplicant, tee_preload_fw, libteec) and Amlogic video
# decoder Trusted Applications (TAs) required on SC2+ SoCs (S905X4, S905X5M, S928X, etc.).
{ lib
, stdenv
, autoPatchelfHook
, gnutar
, gzip
}:

let
  coreelecRev = "e149abb212b7d3d49b0e1363ea6cef6504dd1b06";
  coreelecSrc = builtins.fetchurl {
    url = "https://github.com/CoreELEC/CoreELEC/archive/${coreelecRev}.tar.gz";
    sha256 = "sha256-SlsjRNz8kh4G0NWh1KBvUCF7/eYgs1OwVf8dcUm0B+Y=";
  };
in
stdenv.mkDerivation {
  pname = "amlogic-opentee";
  version = "3.8-${builtins.substring 0 7 coreelecRev}";

  dontUnpack = true;
  nativeBuildInputs = [
    autoPatchelfHook
    gnutar
    gzip
  ];

  installPhase = ''
    runHook preInstall
    work=$(mktemp -d)
    prefix="CoreELEC-${coreelecRev}/projects/Amlogic-ce/packages/linux-drivers/amlogic/opentee_linuxdriver/filesystem/aarch64"
    tar -xzf ${coreelecSrc} -C "$work" "$prefix"

    fs="$work/$prefix"
    mkdir -p "$out/bin" "$out/lib" "$out/share/optee/ta"

    install -m 0755 "$fs/usr/sbin/tee-supplicant" "$out/bin/tee-supplicant"
    install -m 0755 "$fs/usr/sbin/tee_preload_fw" "$out/bin/tee_preload_fw"
    cp -a "$fs/usr/lib/"*.so* "$out/lib/"
    cp -a "$fs/ta/v3.8/dev/." "$out/share/optee/ta/"

    addAutoPatchelfSearchPath "$out/lib"
    runHook postInstall
  '';

  meta = {
    description = "Amlogic OP-TEE supplicant, firmware preloader and video decoder TAs";
    license = lib.licenses.unfree;
    platforms = [ "aarch64-linux" ];
  };
}
