# Standalone Minimal Amlogic S7D NixOS USB Image

Lumon TV builds as a pure Nix flake derivation (`packages.aarch64-linux.lumon-usb-image`, outputting `$out/lumon-s7d-usb.img`) for Amlogic S7D (S905X5M, Mali-G310, 2 GB RAM) boxes, booting straight into `lumon-splash`, `lumon-server`, and `lumon-shell` (patched WPE WebKit with native GPU `lumon-glass()`).

## Partition Layout

| Partition | Label | Filesystem | Contents |
|---|---|---|---|
| 1 (bootable, auto-sized) | `LUMONBOOT` | FAT32 (`ro`) | U-Boot `aml_autoscript`, `cfgload`, repacked `kernel.img` (CoreELEC 5.15 kernel + BusyBox stage-1 initrd), `dtb.img`, `rootfs.sqsh` (zstd-compressed read-only SquashFS rootfs), and any `extraBootFiles` |
| 2 (256 MiB) | `LUMONDATA` | ext4 (`noatime,nodiratime,commit=60`) | Persistent `/var/lib/lumon` (`settings.json`, `ratings.json`, `library-cache.json`, `art/`, `ssh/` host keys) |

All logs (`journald` `Storage=volatile`, `lumon-shell` in `/run/lumon/`), `/tmp`, and caches (`XDG_CACHE_HOME=/tmp/cache`) stay in RAM to minimize USB flash wear.

## Building

1. Add the required CoreELEC vendor files (not distributed in git) to your local Nix store once:
   ```bash
   nix-store --add-fixed sha256 libMali.valhall.g310.so
   nix-store --add-fixed sha256 kernel.img
   nix-store --add-fixed sha256 dtb.img
   nix-store --add-fixed sha256 modules-firmware.tar.gz
   nix-store --add-fixed sha256 vframe_dmabuf.ko
   ```
2. Build the complete USB image purely through Nix:
   ```bash
   nix build .#packages.aarch64-linux.lumon-usb-image
   ```
   The ready-to-flash raw disk image is at `result/lumon-s7d-usb.img`.

3. Flash to a USB thumb drive:
   ```bash
   sudo dd if=result/lumon-s7d-usb.img of=/dev/sdX bs=4M status=progress conv=fsync
   ```

Downstream flakes can customize the image via `lumon-tv.lib.mkLumonUsbImage` (`extraModules`, `extraLogos`, `extraBootFiles`).
