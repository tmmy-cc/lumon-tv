# Builds the U-Boot boot scripts (aml_autoscript, cfgload), a minimal BusyBox stage-1 initrd
# that mounts LABEL=LUMONBOOT (ro), loop-mounts rootfs.sqsh (ro) beneath a tmpfs overlayfs
# and switches to NixOS systemd, and the minified NixOS rootfs tarball.
# Combined with CoreELEC's vendor kernel, DTB, modules and firmware by tools/nixos/build-usb-image.sh
# to produce a low-wear USB-flashable raw disk image for the Amlogic S7D box.
{ lib
, pkgs
, toplevel
}:

let
  closure = pkgs.closureInfo { rootPaths = [ toplevel ]; };

  amlAutoscriptSrc = pkgs.writeText "aml_autoscript.cmd" ''
    defenv
    setenv bootfromnand 0
    setenv upgrade_step 2
    setenv cfgloadsd 'if fatload mmc 0:1 ''${loadaddr} cfgload; then setenv device mmc; setenv devnr 0; setenv partnr 1; source ''${loadaddr}; fi'
    setenv cfgloadusb 'if fatload usb 0:1 ''${loadaddr} cfgload; then setenv device usb; setenv devnr 0; setenv partnr 1; source ''${loadaddr}; fi'
    setenv bootfromsd 'if mmcinfo; then run cfgloadsd; fi'
    setenv bootfromusb 'usb start; if usb storage; then run cfgloadusb; fi'
    setenv bootcmd 'if test ''${bootfromnand} = 1; then setenv bootfromnand 0; saveenv; else run bootfromsd; run bootfromusb; fi; run storeboot'
    if test "''${fdtaddr}" = ""; then setenv fdtaddr ''${dtb_mem_addr}; fi
    saveenv
    run storeargs
    run bootfromsd
    run bootfromusb
  '';

  cfgloadSrc = pkgs.writeText "cfgload.cmd" ''
    echo "Lumon TV NixOS: booting from ''${device} ''${devnr}:''${partnr}"
    setenv vout "1080p60hz"
    setenv frac_rate_policy "0"
    setenv consoleopt "console=tty0 no_console_suspend loglevel=0 vt.global_cursor_default=0"
    setenv rootopt "root=LABEL=LUMONBOOT rootwait ro init=/nix/var/nix/profiles/system/init"
    setenv displayopt "vout=''${vout},dis frac_rate_policy=''${frac_rate_policy} hdmitx=''${hdmitx} hdr_policy=1"
    if test "''${loadaddr_kernel}" != ""; then setenv loadaddr "''${loadaddr_kernel}"; fi
    setenv bootargs "''${bootargs} ''${rootopt} ''${consoleopt} ''${displayopt} quiet"
    fatload ''${device} ''${devnr}:''${partnr} ''${loadaddr} kernel.img
    fatload ''${device} ''${devnr}:''${partnr} ''${dtb_mem_addr} dtb.img
    bootm ''${loadaddr}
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
      boot_dev=$(blkid -L LUMONBOOT 2>/dev/null || true)
      [ -n "$boot_dev" ] && [ -b "$boot_dev" ] && break
      sleep 0.1
    done

    if [ -z "$boot_dev" ]; then
      echo "lumon stage-1: LABEL=LUMONBOOT not found, dropping to shell"
      exec /bin/sh
    fi

    mkdir -p /boot /ro /rw /mnt
    mount -t vfat -o ro "$boot_dev" /boot || exec /bin/sh

    if [ ! -f /boot/rootfs.sqsh ]; then
      echo "lumon stage-1: /boot/rootfs.sqsh not found, dropping to shell"
      exec /bin/sh
    fi

    losetup /dev/loop0 /boot/rootfs.sqsh || exec /bin/sh
    mount -t squashfs -o ro /dev/loop0 /ro || exec /bin/sh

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
    mount --move /boot /mnt/boot 2>/dev/null || true

    exec switch_root /mnt /nix/var/nix/profiles/system/init
  '';

  # Static BusyBox initrd (~1.5 MB) to replace CoreELEC's squashfs initramfs inside kernel.img.
  stage1Initrd = pkgs.runCommand "lumon-stage1-initrd.cpio.gz"
    {
      nativeBuildInputs = [ pkgs.cpio pkgs.gzip ];
    } ''
    mkdir -p root/bin root/dev root/proc root/sys root/boot root/ro root/rw root/mnt
    cp ${pkgs.pkgsStatic.busybox}/bin/busybox root/bin/busybox
    chmod 755 root/bin/busybox
    for applet in sh mount mkdir sleep seq blkid losetup grep uname insmod switch_root echo; do
      ln -s busybox root/bin/$applet
    done
    cp ${stage1Init} root/init
    chmod 755 root/init
    (cd root && find . -print0 | cpio --null -o -H newc --owner 0:0 | gzip -9n) > $out
  '';
in
pkgs.runCommand "lumon-nixos-bundle"
{
  nativeBuildInputs = [
    pkgs.ubootTools
    pkgs.gnutar
    pkgs.gzip
  ];
} ''
  mkdir -p $out/boot

  mkimage -A arm64 -O linux -T script -C none -n "Lumon aml_autoscript" \
    -d ${amlAutoscriptSrc} $out/boot/aml_autoscript
  mkimage -A arm64 -O linux -T script -C none -n "Lumon cfgload" \
    -d ${cfgloadSrc} $out/boot/cfgload
  cp ${stage1Initrd} $out/boot/initrd.cpio.gz

  # Pack the minimal NixOS rootfs closure with /nix/var/nix/profiles/system and /sbin/init.
  mkdir -p root/nix/var/nix/profiles root/sbin root/etc root/boot root/var/lib/lumon
  ln -s ${toplevel} root/nix/var/nix/profiles/system
  ln -s /nix/var/nix/profiles/system/init root/sbin/init
  touch root/etc/NIXOS

  tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
    -cf - -C root . -C / $(sed 's|^/||' ${closure}/store-paths) \
    | gzip -9n > $out/lumon-nixos-rootfs.tar.gz

  cp ${closure}/store-paths $out/store-paths
  echo ${toplevel} > $out/toplevel
''
