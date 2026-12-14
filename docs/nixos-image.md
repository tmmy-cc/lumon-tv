# Standalone Minimal Amlogic S7D NixOS USB Image

Lumon TV builds as a pure Nix flake derivation (`packages.aarch64-linux.lumon-usb-image`, outputting `$out/lumon-s7d-usb.img`) for Amlogic S7D (S905X5M, Mali-G310, 2 GB RAM) boxes, booting straight into `lumon-splash`, `lumon-server`, and `lumon-shell` (patched WPE WebKit with native GPU `lumon-glass()`).

## Partition Layout

| Partition | Label | Filesystem | Contents |
|---|---|---|---|
| 1 (bootable, auto-sized) | `LUMONBOOT` | FAT32 (`ro`) | U-Boot `aml_autoscript`, `cfgload`, repacked `kernel.img` (CoreELEC 5.15 kernel + BusyBox stage-1 initrd), `dtb.img`, `rootfs.sqsh` (zstd-compressed read-only SquashFS rootfs), and any `extraBootFiles` |
| 2 (256 MiB) | `LUMONDATA` | ext4 (`noatime,nodiratime,commit=60`) | Persistent `/var/lib/lumon` (`settings.json`, `ratings.json`, `library-cache.json`, `art/`, `ssh/` host keys) |

All logs (`journald` `Storage=volatile`, `lumon-shell` in `/run/lumon/`), `/tmp`, and caches (`XDG_CACHE_HOME=/tmp/cache`) stay in RAM to minimize USB flash wear.

## Building

All vendor boot artifacts (kernel, DTB, kernel modules/firmware, and Mali-G310 userspace) are fetched automatically by Nix from CoreELEC's official `22.0-Piers_rc2` GitHub release tarball (`nix/coreelec-s7d-vendor.nix`) — no manual file copying is required:

```bash
nix build .#packages.aarch64-linux.lumon-usb-image
```

The ready-to-flash raw disk image is at `result/lumon-s7d-usb.img`.

Flash to a USB thumb drive:

```bash
sudo dd if=result/lumon-s7d-usb.img of=/dev/sdX bs=4M status=progress conv=fsync
```

Downstream flakes can customize the image via `lumon-tv.lib.mkLumonUsbImage` (`extraModules`, `extraLogos`, `extraBootFiles`, `vframeDmabufKo`).
