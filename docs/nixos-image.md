# Standalone Minimal Amlogic NixOS USB Images

Lumon TV builds pure Nix flake USB image closures (`packages.aarch64-linux.lumon-usb-image-<device>`, outputting `$out/lumon-s7d-usb.img`) for the 87 Amlogic devices of the device list (Linux 6.12, aarch64, OpenGL ES 3.2 Mali GPUs across G12A, G12B, SM1, SC2, S4, S5, S6, S7, S7D, and T7 SoC families).

## Partition Layout

| Partition | Label | Filesystem | Contents |
|---|---|---|---|
| 1 (bootable, auto-sized) | `LUMONBOOT` | FAT32 (`ro`) | U-Boot `aml_autoscript`, `cfgload`, repacked `kernel.img` (Linux 6.12 kernel + BusyBox stage-1 initrd), device-specific `dtb.img`, `rootfs-a.sqsh` and `rootfs-b.sqsh` (zstd-compressed read-only SquashFS roots, one per slot) with the file `active-slot` naming the one that boots, and any `extraBootFiles` |
| 2 (256 MiB in the image, 8 GiB after the first start) | `LUMONDATA` | ext4 (`noatime,nodiratime,commit=60`) | Persistent `/var/lib/lumon` (`settings.json`, `ratings.json`, `library-cache.json`, `art/`, `ssh/` host keys) |

The image keeps the data partition small, so that flashing is quick. At every start `lumon-grow-data.service` (`nix/nixos/grow-data.sh`, option `services.lumon.dataGrowMiB`, default 8192, 0 turns it off) grows partition 2 up to that size when the stick has room behind it, and grows the mounted file system to fit. It only touches a plain MBR table in which the data partition is the last one, changes the table only after a dry run of the same change, and does nothing once the partition has its size. The artwork cache lives there and keeps to 1 GiB (see [library.md](library.md)); with the 256 MiB partition of the image, and before the first start grew it, a full disk stopped every image that was not cached yet.

All logs (`journald` `Storage=volatile`, `lumon-shell` in `/run/lumon/`), `/tmp`, and caches (`XDG_CACHE_HOME=/tmp/cache`) stay in RAM to minimize USB flash wear.

## Building

The kernel and the Amlogic drivers are built from the `linux-amlogic` and `common_drivers` sources (`nix/kernel.nix`); the Mali GPU userspace drivers and the wireless firmware are fetched by Nix from the CoreELEC and LibreELEC repositories (`nix/coreelec-vendor.nix`):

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

## Updates

The box has two root slots. `lumon-ota` shows the booted and the next slot; `lumon-ota apply <rootfs.sqsh>` writes a new root into the
other slot and makes it the active one, and the next reboot boots it. The other slot is left as it was. Take `rootfs-a.sqsh` out of a built image (`mcopy -i <image>@@4M ::/rootfs-a.sqsh .`) and copy it to the box.
