# Minified Amlogic NixOS USB Image

Lumon TV can be built as a standalone, USB-flashable minimal NixOS image for Amlogic S7D (S905X5M, Mali-G310, 2 GB RAM) boxes, booting directly into `lumon-server` and `lumon-shell` (patched WPE WebKit with native GPU `lumon-glass()`) without Kodi or CoreELEC userspace.

## Layout

The image uses a 2-partition MBR layout matching Amlogic U-Boot's USB boot flow:

| Partition | Label | Filesystem | Contents |
|-----------|-------|------------|----------|
| 1 (128 MiB, bootable) | `LUMONBOOT` | FAT32 | U-Boot `aml_autoscript`, `cfgload`, repacked `kernel.img` (CoreELEC 5.15.196 kernel + minimal static BusyBox stage-1 initrd), CoreELEC device tree `dtb.img` (`s7d_s905x5m_xiaomi_3rd_gen.dtb`) |
| 2 (auto-sized + 256 MiB) | `LUMONROOT` | ext4 | Minified NixOS closure (`/nix/store`, `/nix/var/nix/profiles/system`, `/sbin/init`), CoreELEC `/lib/modules` + `/lib/firmware` + `vframe_dmabuf.ko`, persistent `/var/lib/lumon` |

## NixOS Configuration

Defined in [nix/nixos/module.nix](../nix/nixos/module.nix), [nix/nixos/configuration.nix](../nix/nixos/configuration.nix), and [nix/nixos/usb-image.nix](../nix/nixos/usb-image.nix):

- **Minified footprint**: disables documentation, man pages, Nix daemon/tools, polkit, sudo, udisks2, logrotate, and default desktop/CLI packages.
- **Services**:
  - `lumon-video-glass.service`: loads `vframe_dmabuf.ko` and sets `amvdec_h265/parameters/double_write_mode=3`.
  - `lumon-server.service`: runs `lumon-server` wrapped with CoreELEC's `libamcodec` (`nix/libamcodec.nix`) and `alsa-lib`, serving the built React UI on `127.0.0.1:8099`.
  - `lumon-shell.service`: runs `lumon-shell --video-backdrop` wrapped with `mali-g310` (`nix/mali-g310.nix`) and `wpewebkit-glass` (`nix/wpewebkit.nix`), supervised for HDMI display mode switches.
  - `systemd-networkd` (DHCP on Ethernet/WiFi) and `sshd` for management.

## Building and Flashing

1. Ensure the Mali G310 blob is in the Linux builder's Nix store (`tools/nix/linux-builder.sh add-file libMali.valhall.g310.so`).
2. Fetch CoreELEC's vendor kernel, S7D DTB, modules and firmware from the box and build the raw USB image:

```sh
tools/nixos/build-usb-image.sh --fetch-from root@coreelec.local
```

3. Flash `build/lumon-s7d-usb.img` onto a USB stick:

```sh
sudo dd if=build/lumon-s7d-usb.img of=/dev/rdiskN bs=4m status=progress
```
