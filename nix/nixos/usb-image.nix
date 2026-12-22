# Pure Nix derivation that builds the complete, ready-to-flash Amlogic USB disk image
# ($out/lumon-s7d-usb.img):
#   - Partition 1 (LUMONBOOT, FAT32, ro): U-Boot aml_autoscript, cfgload & cfgload_env,
#     Android boot.img kernel.img (Nix-built kernel + static BusyBox stage-1 initrd), dtb.img,
#     A/B zstd-compressed read-only SquashFS rootfs slots (rootfs-a.sqsh / rootfs-b.sqsh +
#     active-slot), and any extraBootFiles supplied by downstream callers.
#   - Partition 2 (LUMONDATA, 256 MiB ext4): persistent /var/lib/lumon (settings, art, SSH keys). The system grows it
#     to 8 GiB at the first start when the stick has room (grow-data.sh).
{ lib
, pkgs
, toplevel
, kernel
, dtb
, mediaModulesAml
, gpuAml
, vframeDmabuf
, vendorFirmware
, extraKernelModules ? [ ]
, extraBootFiles ? { }
}:

let
  closure = pkgs.closureInfo { rootPaths = [ toplevel ]; };

  amlAutoscriptSrc = pkgs.writeText "aml_autoscript.cmd" ''
    defenv
    setenv bootfromnand 0
    setenv upgrade_step 2
    setenv cfgload_env 'if fatload ''${device} 0:1 ''${loadaddr} cfgload_env; then env import -t ''${loadaddr} ''${filesize}; run ceboot; fi'
    setenv cfgloadsd 'if fatload mmc 0:1 ''${loadaddr} cfgload; then setenv device mmc; setenv devnr 0; setenv partnr 1; source ''${loadaddr}; autoscr ''${loadaddr}; run cfgload_env; fi'
    setenv cfgloadusb 'if fatload usb 0:1 ''${loadaddr} cfgload; then setenv device usb; setenv devnr 0; setenv partnr 1; source ''${loadaddr}; autoscr ''${loadaddr}; run cfgload_env; fi'
    setenv bootfromsd 'if mmcinfo; then run cfgloadsd; fi'
    setenv bootfromusb 'usb start; if usb storage; then run cfgloadusb; fi'
    setenv bootcmd 'if test ''${bootfromnand} = 1; then setenv bootfromnand 0; saveenv; else run bootfromsd; run bootfromusb; fi; run storeboot'
    if test "''${fdtaddr}" = ""; then setenv fdtaddr ''${dtb_mem_addr}; fi
    saveenv
    run storeargs
    run bootfromsd
    run bootfromusb
  '';

  # The box's U-Boot keeps `dolby_vision_on=1` from the original system: it switched Dolby Vision on for the boot logo and
  # put its own `dolby_vision_on=1` before ours on the kernel command line, which the kernel follows until Lumon TV
  # switches it off again. The first boot clears it in U-Boot's saved environment (once) and rebuilds the arguments.
  cfgloadSrc = pkgs.writeText "cfgload.cmd" ''
    echo "Lumon TV NixOS: booting from ''${device} ''${devnr}:''${partnr}"
    if test "''${dolby_vision_on}" != "0"; then setenv dolby_vision_on 0; setenv dolby_status 0; saveenv; run storeargs; fi
    setenv vout "1080p60hz"
    setenv frac_rate_policy "0"
    setenv consoleopt "console=tty0 no_console_suspend loglevel=3 vt.global_cursor_default=0"
    setenv rootopt "root=LABEL=LUMONBOOT rootwait ro init=/nix/var/nix/profiles/system/init"
    setenv displayopt "vout=''${vout},dis frac_rate_policy=''${frac_rate_policy} hdmitx=''${hdmitx} hdr_policy=1 dolby_vision_on=0 dolby_status=0"
    if test "''${initrd_high}" != ""; then setenv logoaddr "logo_addr=''${initrd_high}"; fi
    if test "''${mac}" = "" && test "''${ethaddr}" != ""; then setenv localmac "mac=''${ethaddr}"; fi
    if test "''${loadaddr_kernel}" != ""; then setenv loadaddr_kernel "0x02000000"; setenv loadaddr "''${loadaddr_kernel}"; fi
    setenv bootargs "''${bootargs} ''${rootopt} ''${consoleopt} ''${localmac} ''${logoaddr} ''${displayopt} quiet"
    fatload ''${device} ''${devnr}:''${partnr} ''${loadaddr} kernel.img
    fatload ''${device} ''${devnr}:''${partnr} ''${dtb_mem_addr} dtb.img
    bootm ''${loadaddr}
    bootm start
    bootm loados
    bootm prep
    bootm go
  '';

  stage1Init = pkgs.writeScript "init" ''
    #!/bin/sh
    export PATH=/bin
    mount -t proc proc /proc
    mount -t sysfs sysfs /sys
    mount -t devtmpfs devtmpfs /dev

    # Wait up to 15 seconds for the USB stick partition LABEL=LUMONBOOT to enumerate.
    boot_dev=""
    for _ in $(seq 1 150); do
      boot_dev=$(findfs LABEL=LUMONBOOT 2>/dev/null || true)
      [ -n "$boot_dev" ] && [ -b "$boot_dev" ] && break
      usleep 100000 2>/dev/null || sleep 1
    done

    if [ -z "$boot_dev" ]; then
      echo "lumon stage-1: LABEL=LUMONBOOT not found, dropping to shell"
      exec /bin/sh
    fi

    mkdir -p /boot /ro /rw /mnt
    mount -t vfat -o ro "$boot_dev" /boot || exec /bin/sh

    slot="a"
    if [ -f /boot/active-slot ]; then
      read -r slot < /boot/active-slot || slot="a"
    fi
    case "$slot" in
      b) order="b a" ;;
      *) order="a b" ;;
    esac

    mounted_slot=""
    for s in $order; do
      img="/boot/rootfs-$s.sqsh"
      [ -f "$img" ] || continue
      losetup -d /dev/loop0 2>/dev/null || true
      if losetup /dev/loop0 "$img" && mount -t squashfs -o ro /dev/loop0 /ro; then
        mounted_slot="$s"
        break
      fi
    done

    if [ -z "$mounted_slot" ] && [ -f /boot/rootfs.sqsh ]; then
      losetup -d /dev/loop0 2>/dev/null || true
      if losetup /dev/loop0 /boot/rootfs.sqsh && mount -t squashfs -o ro /dev/loop0 /ro; then
        mounted_slot="legacy"
      fi
    fi

    if [ -z "$mounted_slot" ]; then
      echo "lumon stage-1: no bootable rootfs slot found, dropping to shell"
      exec /bin/sh
    fi

    # CoreELEC's 5.15 kernel builds overlayfs as a zero-dependency loadable module.
    if ! grep -q overlay /proc/filesystems; then
      ovl_ko="/ro/lib/modules/$(uname -r)/kernel/fs/overlayfs/overlay.ko"
      if [ -f "$ovl_ko" ]; then
        insmod "$ovl_ko" || exec /bin/sh
      else
        echo "lumon stage-1: overlayfs unavailable and $ovl_ko not found"
        exec /bin/sh
      fi
    fi

    mount -t tmpfs -o mode=0755 tmpfs /rw || exec /bin/sh
    mkdir -p /rw/upper /rw/work
    mount -t overlay overlay -o lowerdir=/ro,upperdir=/rw/upper,workdir=/rw/work /mnt || exec /bin/sh
    # NixOS system.etc.overlay needs a non-overlayfs backing filesystem for /.rw-etc/upper and work.
    mkdir -p /mnt/.rw-etc
    mount -t tmpfs -o mode=0755 tmpfs /mnt/.rw-etc || exec /bin/sh
    echo "$mounted_slot" > /mnt/.lumon-slot
    mount --move /boot /mnt/boot 2>/dev/null || true

    exec switch_root /mnt /nix/var/nix/profiles/system/init
  '';

  # Static BusyBox initrd (~850 KB) replacing CoreELEC's squashfs initramfs inside kernel.img.
  stage1Initrd = pkgs.runCommand "lumon-stage1-initrd.cpio.gz"
    {
      nativeBuildInputs = [ pkgs.cpio pkgs.gzip ];
    } ''
    mkdir -p root/bin root/dev root/proc root/sys root/boot root/ro root/rw root/mnt
    cp ${pkgs.pkgsStatic.busybox}/bin/busybox root/bin/busybox
    chmod 755 root/bin/busybox
    for applet in sh mount mkdir sleep usleep seq findfs blkid switch_root echo losetup grep uname insmod; do
      ln -s busybox root/bin/$applet
    done
    cp ${stage1Init} root/init
    chmod 755 root/init
    (cd root && find . -print0 | cpio --null -o -H newc --owner 0:0 | gzip -9n) > $out
  '';

  copyExtraBootFiles = lib.concatStringsSep "\n" (lib.mapAttrsToList
    (name: src: "cp ${lib.escapeShellArg (toString src)} \"$work/boot/${name}\"")
    extraBootFiles);
in
pkgs.runCommand "lumon-s7d-usb-image"
{
  nativeBuildInputs = [
    pkgs.ubootTools
    pkgs.gnutar
    pkgs.gzip
    pkgs.kmod
    pkgs.python3
    pkgs.dosfstools
    pkgs.mtools
    pkgs.e2fsprogs
    pkgs.util-linux
    pkgs.squashfsTools
  ];
} ''
  set -euo pipefail
  work=$(mktemp -d)
  mkdir -p "$work/boot" "$work/root/nix/var/nix/profiles" "$work/root/sbin" "$work/root/etc" "$work/root/boot" "$work/root/var/lib/lumon" "$out"

  # 1. U-Boot scripts (+ cfgload_env for restricted U-Boots without source/autoscr)
  mkimage -A arm64 -O linux -T script -C none -n "Lumon aml_autoscript" \
    -d ${amlAutoscriptSrc} "$work/boot/aml_autoscript"
  mkimage -A arm64 -O linux -T script -C none -n "Lumon cfgload" \
    -d ${cfgloadSrc} "$work/boot/cfgload"
  printf 'ceboot=%s' "$(grep -v '^$' ${cfgloadSrc} | sed '$!s/$/; \\/')" > "$work/boot/cfgload_env"

  # 2. Pack Android boot.img from Nix-built Image.lzo and our BusyBox stage-1 initrd
  #    Matches CoreELEC Amlogic-no mkbootimg (--base 0x0 --kernel_offset 0x2000000).
  python3 - "$work/boot/kernel.img" "${kernel}/Image.lzo" "${stage1Initrd}" <<'PY'
import hashlib, struct, sys
out_path, kernel_path, initrd_path = sys.argv[1], sys.argv[2], sys.argv[3]
kernel = open(kernel_path, "rb").read()
initrd = open(initrd_path, "rb").read()
page_sz = 2048
align = lambda n: (n + page_sz - 1) // page_sz * page_sz
sha = hashlib.sha1()
for blob in (kernel, initrd):
    sha.update(blob)
    sha.update(struct.pack("<I", len(blob)))
sha.update(struct.pack("<I", 0))
hdr = bytearray(page_sz)
hdr[0:8] = b"ANDROID!"
struct.pack_into(
    "<8I", hdr, 8,
    len(kernel), 0x02000000,
    len(initrd), 0x01000000,
    0, 0x00f00000,
    0x00000100, page_sz,
)
hdr[576:596] = sha.digest()
with open(out_path, "wb") as f:
    f.write(hdr)
    f.write(kernel + b"\x00" * (align(len(kernel)) - len(kernel)))
    f.write(initrd + b"\x00" * (align(len(initrd)) - len(initrd)))
print(f"packed kernel.img: kernel={len(kernel)} bytes, initrd={len(initrd)} bytes")
PY

  # 3. Assemble zstd-compressed read-only SquashFS rootfs (NixOS closure + Nix kernel modules + firmware)
  ln -s ${toplevel} "$work/root/nix/var/nix/profiles/system"
  ln -s /nix/var/nix/profiles/system/init "$work/root/sbin/init"
  touch "$work/root/etc/NIXOS"
  while IFS= read -r store_path; do
    mkdir -p "$work/root$(dirname "$store_path")"
    cp -a "$store_path" "$work/root$store_path"
  done < ${closure}/store-paths

  # Copy vendor firmware blobs; all kernel modules come from Nix builds.
  kver=$(cat "${kernel}/kernel-release")
  mkdir -p "$work/root/lib/modules/$kver/extra" "$work/root/lib/firmware"
  cp -a "${vendorFirmware}/." "$work/root/lib/firmware/"
  cp -a "${kernel}/lib/modules/$kver/." "$work/root/lib/modules/$kver/"
  chmod -R u+w "$work/root/lib/modules/$kver" "$work/root/lib/firmware"
  for modpkg in "${mediaModulesAml}" "${gpuAml}" "${vframeDmabuf}" ${lib.concatMapStringsSep " " (p: "\"${p}\"") extraKernelModules}; do
    if [ -d "$modpkg/lib/modules/$kver" ]; then
      cp -a "$modpkg/lib/modules/$kver/." "$work/root/lib/modules/$kver/"
      chmod -R u+w "$work/root/lib/modules/$kver"
    fi
    if [ -d "$modpkg/lib/firmware" ]; then
      cp -a "$modpkg/lib/firmware/." "$work/root/lib/firmware/"
      chmod -R u+w "$work/root/lib/firmware"
    fi
  done
  depmod -b "$work/root" "$kver"

  mksquashfs "$work/root" "$work/boot/rootfs-a.sqsh" \
    -comp zstd -Xcompression-level 15 -noappend -all-root -no-progress
  printf 'a\n' > "$work/boot/active-slot"

  # 4. Partition 1: auto-sized FAT32 LUMONBOOT sized for A/B rootfs slots (+128 MiB headroom)
  cp "${dtb}" "$work/boot/dtb.img"
  ${copyExtraBootFiles}

  boot_bytes=0
  for f in "$work/boot/"*; do
    sz=$(stat -c %s "$f")
    boot_bytes=$((boot_bytes + sz))
  done
  rootfs_bytes=$(stat -c %s "$work/boot/rootfs-a.sqsh")
  boot_mb=$(( (boot_bytes + rootfs_bytes + 1048575) / 1048576 + 128 ))
  truncate -s "''${boot_mb}M" "$work/boot.fat"
  mkfs.vfat -F 32 -n LUMONBOOT "$work/boot.fat" >/dev/null
  for f in "$work/boot/"*; do
    mcopy -i "$work/boot.fat" "$f" "::/$(basename "$f")"
  done

  # 5. Partition 2: 256 MiB persistent ext4 LUMONDATA (/var/lib/lumon)
  data_mb=256
  mkdir -p "$work/data/art" "$work/data/ssh"
  chmod 0700 "$work/data/ssh"
  truncate -s "''${data_mb}M" "$work/data.ext4"
  mkfs.ext4 -q -L LUMONDATA -d "$work/data" "$work/data.ext4"

  # 6. Assemble MBR disk image: 4 MiB gap + boot_mb FAT32 + data_mb ext4
  boot_sectors=$((boot_mb * 2048))
  part2_start=$((8192 + boot_sectors))
  total_mb=$((4 + boot_mb + data_mb))
  img="$out/lumon-s7d-usb.img"
  truncate -s "''${total_mb}M" "$img"
  sfdisk "$img" >/dev/null <<EOF
label: dos
start=8192, size=''${boot_sectors}, type=c, bootable
start=''${part2_start}, type=83
EOF
  dd if="$work/boot.fat" of="$img" bs=1M seek=4 conv=notrunc status=none
  dd if="$work/data.ext4" of="$img" bs=1M seek=$((4 + boot_mb)) conv=notrunc status=none
  ls -lh "$img"
''
