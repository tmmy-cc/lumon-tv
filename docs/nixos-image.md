# Standalone Minimal Amlogic NixOS USB Images

Lumon TV builds pure Nix flake USB image closures (`packages.aarch64-linux.lumon-usb-image-<device>`, outputting `$out/lumon-s7d-usb.img`) for all 87 Amlogic devices supported by CoreELEC-Amlogic-no (Linux 5.15, aarch64, OpenGL ES 3.2 Mali GPUs across G12A, G12B, SM1, SC2, S4, S5, S6, S7, S7D, and T7 SoC families).

## Partition Layout

| Partition | Label | Filesystem | Contents |
|---|---|---|---|
| 1 (bootable, auto-sized) | `LUMONBOOT` | FAT32 (`ro`) | U-Boot `aml_autoscript`, `cfgload`, repacked `kernel.img` (CoreELEC 5.15 kernel + BusyBox stage-1 initrd), device-specific `dtb.img`, `rootfs.sqsh` (zstd-compressed read-only SquashFS rootfs), and any `extraBootFiles` |
| 2 (256 MiB) | `LUMONDATA` | ext4 (`noatime,nodiratime,commit=60`) | Persistent `/var/lib/lumon` (`settings.json`, `ratings.json`, `library-cache.json`, `art/`, `ssh/` host keys) |

All logs (`journald` `Storage=volatile`, `lumon-shell` in `/run/lumon/`), `/tmp`, and caches (`XDG_CACHE_HOME=/tmp/cache`) stay in RAM to minimize USB flash wear.

## Building

All vendor boot artifacts (kernel, all 87 DTBs, kernel modules/firmware, and all 5 Mali GPU userspace drivers) are fetched automatically by Nix from CoreELEC's official `22.0-Piers_rc2` GitHub release tarball (`nix/coreelec-vendor.nix`):

```bash
# Example: Xiaomi TV Box S 3rd Gen (S7D / Mali-G310)
nix build .#packages.aarch64-linux.lumon-usb-image-s7d_s905x5m_xiaomi_3rd_gen

# Example: Ugoos AM6B+ (G12B / Mali-G52)
nix build .#packages.aarch64-linux.lumon-usb-image-g12b_s922x_ugoos_am6b

# Example: Ugoos SK1 (S5 / Mali-G57)
nix build .#packages.aarch64-linux.lumon-usb-image-s5_s928x_ugoos_sk1_8g

# List all supported device targets
nix eval .#lib.amlogicDevices --apply builtins.attrNames
```

Flash to a USB thumb drive:

```bash
sudo dd if=result/lumon-s7d-usb.img of=/dev/sdX bs=4M status=progress conv=fsync
```

Downstream flakes can customize any device image via `lumon-tv.lib.mkLumonUsbImage` (`device`, `extraModules`, `extraLogos`, `extraBootFiles`, `vframeDmabufKo`).
