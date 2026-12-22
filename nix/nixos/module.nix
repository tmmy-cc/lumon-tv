# NixOS module for a minified Amlogic Lumon TV appliance.
# Boots straight into lumon-server and lumon-shell (WPE WebKit with native lumon-glass())
# using the CoreELEC vendor 5.15 kernel, device tree, and Mali G310 userspace.
{ config
, lib
, pkgs
, ...
}:

let
  cfg = config.services.lumon;
  webRoot =
    if cfg.extraLogos == null then cfg.uiPackage else
    pkgs.runCommand "lumon-ui-with-logos" { } ''
      cp -r ${cfg.uiPackage} $out
      chmod -R u+w $out
      mkdir -p $out/logos
      cp -r ${cfg.extraLogos}/. $out/logos/
    '';

  alsaConfDir = pkgs.runCommand "lumon-alsa-conf" { } ''
    mkdir -p $out
    cp -rs ${pkgs.alsa-lib}/share/alsa/* $out/
    chmod u+w $out/cards
    cat > $out/cards/AML-AUGESOUND.conf <<'EOF'
    AML-AUGESOUND.pcm.default {
      @args [ CARD ]
      @args.CARD { type string }
      type softvol
      slave.pcm {
        type plug
        slave {
          pcm {
            type hw
            card $CARD
            device 1
          }
        }
      }
      control {
        name "PCM Playback Volume"
        card $CARD
      }
    }

    <confdir:pcm/surround71.conf>

    AML-AUGESOUND.pcm.surround71.0 {
      @args [ CARD ]
      @args.CARD { type string }
      type softvol
      slave.pcm {
        type plug
        slave {
          pcm {
            type hw
            card $CARD
            device 3
          }
        }
      }
      control {
        name "LPCM Playback Volume"
        card $CARD
      }
    }

    <confdir:pcm/hdmi.conf>

    AML-AUGESOUND.pcm.hdmi.0 {
      @args [ CARD AES0 AES1 AES2 AES3 ]
      @args.CARD { type string }
      @args.AES0 { type integer }
      @args.AES1 { type integer }
      @args.AES2 { type integer }
      @args.AES3 { type integer }
      type hooks
      slave.pcm {
        type hw
        card $CARD
        device 0
        format S16_LE
      }
      hooks.0 {
        type ctl_elems
        hook_args [
          {
            interface MIXER
            name "IEC958 Playback Default"
            lock true
            preserve true
            optional true
            value [ $AES0 $AES1 $AES2 $AES3 ]
          }
        ]
      }
    }

    <confdir:pcm/iec958.conf>

    AML-AUGESOUND.pcm.iec958.0 {
      @args [ CARD AES0 AES1 AES2 AES3 ]
      @args.CARD { type string }
      @args.AES0 { type integer }
      @args.AES1 { type integer }
      @args.AES2 { type integer }
      @args.AES3 { type integer }
      type hooks
      slave.pcm {
        type hw
        card $CARD
        device 2
        format S16_LE
      }
      hooks.0 {
        type ctl_elems
        hook_args [
          {
            interface MIXER
            name "IEC958 Playback Default"
            lock true
            preserve true
            optional true
            value [ $AES0 $AES1 $AES2 $AES3 ]
          }
        ]
      }
    }
    EOF
  '';

  lumonOta = pkgs.writeShellScriptBin "lumon-ota" ''
    set -eu

    booted_slot="a"
    [ -f /.lumon-slot ] && read -r booted_slot < /.lumon-slot || true
    case "$booted_slot" in
      b) target_slot="a" ;;
      *) target_slot="b" ;;
    esac

    remount_ro() {
      sync
      mount -o remount,ro /boot 2>/dev/null || true
    }

    cmd="''${1:-status}"
    case "$cmd" in
      status)
        next_slot="a"
        [ -f /boot/active-slot ] && read -r next_slot < /boot/active-slot || true
        printf 'booted_slot: %s\nnext_slot:   %s\ninactive:    %s\n' "$booted_slot" "$next_slot" "$target_slot"
        ls -lh /boot/rootfs-*.sqsh /boot/active-slot 2>/dev/null || true
        df -h /boot
        ;;
      apply)
        src="''${2:-}"
        if [ -z "$src" ] || [ ! -f "$src" ]; then
          echo "usage: lumon-ota apply <rootfs.sqsh> [kernel.img] [dtb.img]" >&2
          exit 2
        fi
        magic=$(dd if="$src" bs=4 count=1 2>/dev/null || true)
        if [ "$magic" != "hsqs" ]; then
          echo "lumon-ota: $src is not a SquashFS image" >&2
          exit 1
        fi
        trap remount_ro EXIT
        mount -o remount,rw /boot
        cp "$src" "/boot/rootfs-$target_slot.sqsh"
        if [ -n "''${3:-}" ] && [ -f "$3" ]; then
          cp "$3" /boot/kernel.img
        fi
        if [ -n "''${4:-}" ] && [ -f "$4" ]; then
          cp "$4" /boot/dtb.img
        fi
        printf '%s\n' "$target_slot" > /boot/active-slot
        sync
        echo "lumon-ota: staged slot $target_slot and set active-slot=$target_slot (reboot to switch)"
        ;;
      rollback)
        next_slot="a"
        [ -f /boot/active-slot ] && read -r next_slot < /boot/active-slot || true
        case "$next_slot" in
          b) prev_slot="a" ;;
          *) prev_slot="b" ;;
        esac
        if [ ! -f "/boot/rootfs-$prev_slot.sqsh" ]; then
          echo "lumon-ota: /boot/rootfs-$prev_slot.sqsh does not exist" >&2
          exit 1
        fi
        trap remount_ro EXIT
        mount -o remount,rw /boot
        printf '%s\n' "$prev_slot" > /boot/active-slot
        sync
        echo "lumon-ota: active-slot set to $prev_slot (reboot to switch)"
        ;;
      *)
        echo "usage: lumon-ota <status|apply <rootfs.sqsh> [kernel.img] [dtb.img]|rollback>" >&2
        exit 2
        ;;
    esac
  '';
in
{
  options.services.lumon = {
    enable = lib.mkEnableOption "Lumon TV appliance (lumon-server + WPE lumon-shell)";

    serverPackage = lib.mkOption {
      type = lib.types.package;
      description = "Package providing lumon-server.";
    };

    shellPackage = lib.mkOption {
      type = lib.types.package;
      description = "Package providing lumon-shell wrapped with patched WPE WebKit and Mali G310.";
    };

    uiPackage = lib.mkOption {
      type = lib.types.package;
      description = "Built React UI directory served by lumon-server.";
    };

    opteePackage = lib.mkOption {
      type = lib.types.nullOr lib.types.package;
      default = null;
      description = "Optional OP-TEE supplicant, firmware preloader and Amlogic video decoder TAs.";
    };

    extraLogos = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = "Optional directory of extra format logo SVGs/PNGs overlaid into web/logos/.";
    };

    port = lib.mkOption {
      type = lib.types.port;
      default = 8099;
      description = "Local TCP port on which lumon-server listens.";
    };

    remotePort = lib.mkOption {
      type = lib.types.nullOr lib.types.port;
      default = null;
      description = ''
        TCP port on all interfaces that serves the phone remote (/remote/) and nothing else of the API.
        Null keeps the remote off.
      '';
    };

    mdblistClientId = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = ''
        Client id of an app registered at mdblist.com/developer. Offers the MDBList sign-in in the settings, which adds the
        Rotten Tomatoes and Metacritic scores of TV shows. Null leaves it out.
      '';
    };

    defaultMode = lib.mkOption {
      type = lib.types.str;
      default = "1080p60hz";
      description = "Default HDMI display mode for the UI.";
    };

    dataGrowMiB = lib.mkOption {
      type = lib.types.ints.unsigned;
      default = 8192;
      description = ''
        Size in MiB to which the data partition grows at the start when the stick has room after it (the image has 256 MiB,
        the stick it is written to is many times larger); 0 leaves it as it is. See `grow-data.sh`.
      '';
    };

    dataDir = lib.mkOption {
      type = lib.types.path;
      default = "/var/lib/lumon";
      description = "Persistent directory for settings, library cache, artwork and ratings.";
    };
  };

  config = lib.mkIf cfg.enable {
    # External CoreELEC vendor kernel and device tree live on the FAT32 boot partition.
    boot.kernel.enable = false;
    boot.loader.grub.enable = false;
    boot.loader.generic-extlinux-compatible.enable = false;
    boot.initrd.enable = false;
    boot.enableContainers = false;
    hardware.enableRedistributableFirmware = false;

    boot.tmp.useTmpfs = true;
    swapDevices = [ ];

    # Stage-1 initrd mounts rootfs.sqsh (ro) + tmpfs (rw) as an overlayfs root.
    fileSystems."/" = {
      device = "overlay";
      fsType = "overlay";
    };

    fileSystems."/boot" = {
      device = "/dev/disk/by-label/LUMONBOOT";
      fsType = "vfat";
      options = [ "nofail" "ro" ];
    };

    fileSystems.${toString cfg.dataDir} = {
      device = "/dev/disk/by-label/LUMONDATA";
      fsType = "ext4";
      options = [ "noatime" "nodiratime" "commit=60" ];
    };

    # Keep journal logs in RAM to avoid USB flash wear.
    services.journald.settings.Journal = {
      Storage = "volatile";
      RuntimeMaxUse = "24M";
    };

    # Minified NixOS footprint: strip docs, Nix tooling, polkit, sudo, Perl and extra defaults.
    documentation.enable = false;
    documentation.man.enable = false;
    documentation.doc.enable = false;
    documentation.info.enable = false;
    documentation.nixos.enable = false;
    programs.command-not-found.enable = false;
    programs.bash.completion.enable = false;
    nix.enable = false;
    security.polkit.enable = false;
    security.sudo.enable = false;
    services.udisks2.enable = false;
    services.logrotate.enable = false;
    services.userborn.enable = true;
    system.switch.enable = false;
    system.etc.overlay.enable = true;
    users.defaultUserShell = "${pkgs.busybox}/bin/ash";
    environment.binsh = "${pkgs.busybox}/bin/sh";
    environment.shells = lib.mkForce [ "${pkgs.busybox}/bin/ash" "${pkgs.busybox}/bin/sh" ];
    environment.defaultPackages = lib.mkForce [ ];
    environment.systemPackages = with pkgs; [
      busybox
      kmod
      iproute2
      lumonOta
    ];

    networking = {
      hostName = lib.mkDefault "lumon-tv";
      useNetworkd = true;
      useDHCP = false;
      dhcpcd.enable = false;
      firewall.enable = false;
    };

    systemd.network.networks."10-lan" = {
      matchConfig.Name = "eth* en* wlan*";
      networkConfig.DHCP = "yes";
      # The DHCP identity comes from the hardware address. The default derives it from the machine id, which is new at
      # every boot (the root file system lives in RAM): the box got a new IPv6 address each time, and the router's DNS
      # kept giving phones the old ones for a while.
      dhcpV4Config.DUIDType = "link-layer";
      dhcpV6Config.DUIDType = "link-layer";
    };

    # Serve mDNS (.local) via IPv4 only so clients never resolve stale/unreachable global IPv6 addresses.
    services.resolved.settings.Resolve.MulticastDNS = false;

    services.avahi = {
      enable = true;
      settings = {
        server = {
          use-ipv4 = true;
          use-ipv6 = false;
        };
        publish = {
          disable-publishing = false;
          publish-addresses = true;
          publish-aaaa-on-ipv4 = false;
        };
      };
    };

    services.openssh = {
      enable = true;
      hostKeys = [
        {
          path = "${cfg.dataDir}/ssh/ssh_host_ed25519_key";
          type = "ed25519";
        }
        {
          path = "${cfg.dataDir}/ssh/ssh_host_rsa_key";
          type = "rsa";
          bits = 4096;
        }
      ];
      settings = {
        PermitRootLogin = lib.mkDefault "prohibit-password";
        PasswordAuthentication = lib.mkDefault false;
      };
    };

    systemd.tmpfiles.rules = [
      "d ${cfg.dataDir} 0755 root root -"
      "d ${cfg.dataDir}/art 0755 root root -"
      "d ${cfg.dataDir}/ssh 0700 root root -"
      "d /run/lumon 0755 root root -"
      "d /tmp/cache 0755 root root -"
    ];

    systemd.services.lumon-splash = {
      description = "Animated Lumon TV boot splash on /dev/fb0";
      wantedBy = [ "sysinit.target" ];
      after = [ "systemd-udevd.service" ];
      before = [ "basic.target" "lumon-server.service" ];
      unitConfig.DefaultDependencies = false;
      serviceConfig = {
        ExecStart = "${cfg.serverPackage}/bin/lumon-splash";
        KillSignal = "SIGTERM";
        TimeoutStopSec = 2;
      };
    };

    systemd.services.lumon-optee-supplicant = lib.mkIf (cfg.opteePackage != null) {
      description = "OP-TEE supplicant for Amlogic hardware video decoder firmware";
      wantedBy = [ "multi-user.target" ];
      before = [ "lumon-optee-preload.service" "lumon-server.service" ];
      unitConfig.ConditionPathExists = "/dev/teepriv0";
      serviceConfig = {
        ExecStartPre = pkgs.writeShellScript "lumon-optee-setup" ''
          soc=$(${pkgs.busybox}/bin/awk '/SoC[ \t]*:/ {printf "%s", $3}' /proc/cpuinfo)
          mkdir -p /run/optee_armtz /usr/lib
          ln -sfn /run/optee_armtz /lib/optee_armtz
          ln -sfn /run/optee_armtz /usr/lib/optee_armtz
          if [ -n "$soc" ] && [ -d "${cfg.opteePackage}/share/optee/ta/$soc" ]; then
            ln -sfn "${cfg.opteePackage}/share/optee/ta/$soc"/*.ta /run/optee_armtz/
          fi
          if [ -n "$soc" ] && [ -f "/lib/firmware/video/$soc/video_ucode.bin" ]; then
            ln -sfn "$soc/video_ucode.bin" /lib/firmware/video/video_ucode.bin
          fi
        '';
        ExecStart = "${cfg.opteePackage}/bin/tee-supplicant";
        Restart = "on-failure";
        RestartSec = 2;
      };
    };

    systemd.services.lumon-optee-preload = lib.mkIf (cfg.opteePackage != null) {
      description = "Preload signed Amlogic video decoder firmware into OP-TEE";
      wantedBy = [ "multi-user.target" ];
      after = [ "lumon-optee-supplicant.service" ];
      before = [ "lumon-server.service" ];
      unitConfig.ConditionPathExists = "/dev/tee0";
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
      };
      script = ''
        for _ in 1 2 3 4 5; do
          if ${cfg.opteePackage}/bin/tee_preload_fw /lib/firmware/video/video_ucode.bin; then
            exit 0
          fi
          sleep 1
        done
        exit 1
      '';
    };

    systemd.services.lumon-video-glass = {
      description = "Load Amlogic vframe_dmabuf module and enable double_write_mode=3";
      wantedBy = [ "multi-user.target" ];
      before = [ "lumon-server.service" ];
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
      };
      script = ''
        if [ -f /lib/modules/$(uname -r)/extra/vframe_dmabuf.ko ]; then
          ${pkgs.kmod}/bin/insmod /lib/modules/$(uname -r)/extra/vframe_dmabuf.ko || true
        fi
        if [ -w /sys/module/amvdec_h265/parameters/double_write_mode ]; then
          echo 3 > /sys/module/amvdec_h265/parameters/double_write_mode || true
        fi
      '';
    };

    # The image has a 256 MiB data partition; grow it into the free room of the stick, so that the art cache has space.
    # It only orders itself before the server: a failure leaves the partition as it was and does not stop the boot.
    systemd.services.lumon-grow-data = lib.mkIf (cfg.dataGrowMiB > 0) {
      description = "Grow the data partition into the free room of the stick";
      wantedBy = [ "multi-user.target" ];
      before = [ "lumon-server.service" ];
      after = [ "local-fs.target" ];
      unitConfig.RequiresMountsFor = toString cfg.dataDir;
      path = [ pkgs.util-linux pkgs.e2fsprogs pkgs.coreutils ];
      environment = {
        LUMON_DATA_MIB = toString cfg.dataGrowMiB;
        LUMON_DATA_MOUNT = toString cfg.dataDir;
      };
      serviceConfig = {
        Type = "oneshot";
        RemainAfterExit = true;
        ExecStart = "${pkgs.bash}/bin/bash ${./grow-data.sh}";
      };
    };

    systemd.services.lumon-server = {
      description = "Lumon TV backend server, Amlogic hardware player and WPE WebKit shell";
      wantedBy = [ "multi-user.target" ];
      after = [ "local-fs.target" "network.target" "lumon-video-glass.service" ];
      environment = {
        LUMON_BIND = "127.0.0.1:${toString cfg.port}";
        LUMON_WEB = "${webRoot}";
        LUMON_SETTINGS = "${cfg.dataDir}/settings.json";
        LUMON_CACHE = "${cfg.dataDir}/library-cache.json";
        LUMON_ART = "${cfg.dataDir}/art";
        LUMON_RATINGS = "${cfg.dataDir}/ratings.json";
        LUMON_DEFAULT_MODE = cfg.defaultMode;
        LUMON_KEYBOARDS = "1";
        LUMON_SHELL_BIN = "${cfg.shellPackage}/bin/lumon-shell";
        LUMON_SHELL_ARGS = "--video-backdrop";
        LUMON_INITIAL_PAGE = "index.html?video=1&cssglass=1&nosplash=1";
        LUMON_SHELL_LOG = "/run/lumon/shell.log";
        XDG_CACHE_HOME = "/tmp/cache";
        ALSA_CONFIG_DIR = "${alsaConfDir}";
      } // lib.optionalAttrs (cfg.mdblistClientId != null) {
        LUMON_MDBLIST_CLIENT_ID = cfg.mdblistClientId;
      } // lib.optionalAttrs (cfg.remotePort != null) {
        # IPv6 and IPv4 on one socket: the name of the box has IPv6 addresses, which phones try first
        LUMON_REMOTE_BIND = "[::]:${toString cfg.remotePort}";
      };
      serviceConfig = {
        ExecStartPre = "-${pkgs.systemd}/bin/systemctl stop lumon-splash.service";
        ExecStart = "${cfg.serverPackage}/bin/lumon-server";
        Restart = "always";
        RestartSec = 3;
        TimeoutStopSec = 45;
        KillMode = "mixed";
        SuccessExitStatus = 143;
        TTYPath = "/dev/tty1";
        StandardInput = "tty";
      };
    };

    # Keep boot quiet so the Lumon boot animation is the first visual after the kernel,
    # and prevent getty/autovt from grabbing /dev/tty1.
    systemd.services."getty@tty1".enable = false;
    systemd.services."autovt@tty1".enable = false;
    systemd.services."getty@".enable = false;
    systemd.services."autovt@".enable = false;
    system.stateVersion = "25.05";
  };
}
