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

  modeSupervisor = pkgs.writeShellScript "lumon-shell-supervisor" ''
    set -u
    req_file="/run/lumon/mode.req"
    mode="${cfg.defaultMode}"
    url="http://127.0.0.1:${toString cfg.port}/index.html?video=1&cssglass=1"

    while true; do
      rm -f "$req_file"
      ${cfg.shellPackage}/bin/lumon-shell \
        --url "$url" \
        --mode "$mode" \
        --alpha \
        --video-backdrop &
      shell_pid=$!

      while kill -0 "$shell_pid" 2>/dev/null; do
        if [ -s "$req_file" ]; then
          next_mode=$(sed -n '1p' "$req_file")
          next_page=$(sed -n '2p' "$req_file")
          kill "$shell_pid" 2>/dev/null || true
          wait "$shell_pid" 2>/dev/null || true
          [ -n "$next_mode" ] && mode="$next_mode"
          if [ -n "$next_page" ]; then
            url="http://127.0.0.1:${toString cfg.port}/$next_page"
          else
            url="http://127.0.0.1:${toString cfg.port}/index.html?video=1&cssglass=1&nosplash=1"
          fi
          break
        fi
        sleep 0.1
      done
      wait "$shell_pid" 2>/dev/null || true
      sleep 0.2
    done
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

    port = lib.mkOption {
      type = lib.types.port;
      default = 8099;
      description = "Local TCP port on which lumon-server listens.";
    };

    defaultMode = lib.mkOption {
      type = lib.types.str;
      default = "1080p60hz";
      description = "Default HDMI display mode for the UI.";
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

    fileSystems."/" = {
      device = "/dev/disk/by-label/LUMONROOT";
      fsType = "ext4";
    };

    fileSystems."/boot" = {
      device = "/dev/disk/by-label/LUMONBOOT";
      fsType = "vfat";
      options = [ "nofail" "ro" ];
    };

    # Minified NixOS footprint: strip docs, Nix tooling, polkit, sudo and extra defaults.
    documentation.enable = false;
    documentation.man.enable = false;
    documentation.doc.enable = false;
    documentation.info.enable = false;
    documentation.nixos.enable = false;
    programs.command-not-found.enable = false;
    nix.enable = false;
    security.polkit.enable = false;
    security.sudo.enable = false;
    services.udisks2.enable = false;
    services.logrotate.enable = false;
    environment.defaultPackages = lib.mkForce [ ];
    environment.systemPackages = with pkgs; [
      coreutils
      kmod
      iproute2
      procps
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
    };

    services.openssh = {
      enable = true;
      settings = {
        PermitRootLogin = lib.mkDefault "prohibit-password";
        PasswordAuthentication = lib.mkDefault false;
      };
    };

    systemd.tmpfiles.rules = [
      "d ${cfg.dataDir} 0755 root root -"
      "d ${cfg.dataDir}/art 0755 root root -"
      "d /run/lumon 0755 root root -"
    ];

    systemd.services.lumon-video-glass = {
      description = "Load Amlogic vframe_dmabuf module and enable double_write_mode=3";
      wantedBy = [ "multi-user.target" ];
      before = [ "lumon-shell.service" ];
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

    systemd.services.lumon-server = {
      description = "Lumon TV backend server and Amlogic hardware player";
      wantedBy = [ "multi-user.target" ];
      after = [ "local-fs.target" "network.target" ];
      environment = {
        LUMON_BIND = "127.0.0.1:${toString cfg.port}";
        LUMON_WEB = "${cfg.uiPackage}";
        LUMON_SETTINGS = "${cfg.dataDir}/settings.json";
        LUMON_CACHE = "${cfg.dataDir}/library-cache.json";
        LUMON_ART = "${cfg.dataDir}/art";
        LUMON_RATINGS = "${cfg.dataDir}/ratings.json";
        LUMON_MODE_REQUEST = "/run/lumon/mode.req";
        LUMON_DEFAULT_MODE = cfg.defaultMode;
        LUMON_KEYBOARDS = "1";
      };
      serviceConfig = {
        ExecStart = "${cfg.serverPackage}/bin/lumon-server";
        Restart = "always";
        RestartSec = 1;
      };
    };

    systemd.services.lumon-shell = {
      description = "Lumon TV WPE WebKit shell with native GPU glass";
      wantedBy = [ "multi-user.target" ];
      after = [ "lumon-server.service" "lumon-video-glass.service" ];
      requires = [ "lumon-server.service" ];
      serviceConfig = {
        ExecStart = "${modeSupervisor}";
        Restart = "always";
        RestartSec = 1;
        TTYPath = "/dev/tty1";
        StandardInput = "tty";
      };
    };

    # Keep boot quiet so the Lumon boot animation is the first visual after the kernel.
    systemd.services."getty@tty1".enable = false;
    system.stateVersion = "25.05";
  };
}
