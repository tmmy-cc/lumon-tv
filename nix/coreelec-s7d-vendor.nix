# CoreELEC S7D vendor boot artifacts (kernel, DTB, modules/firmware) and local vframe_dmabuf.ko,
# required locally via nix-store --add-fixed sha256 so no vendor binaries are distributed in git.
{ requireFile
}:

{
  kernel = requireFile {
    name = "kernel.img";
    sha256 = "1acw7wr6pblfapydlx66gg1jxc4wj4hamlnhy5inmw6391l85cc8";
    message = ''
      CoreELEC's vendor kernel.img is not distributed. Copy it from an S7D box and add it to the Nix store:
        scp root@coreelec.local:/flash/kernel.img .
        nix-store --add-fixed sha256 kernel.img
    '';
  };

  dtb = requireFile {
    name = "dtb.img";
    sha256 = "0m5lqin241b40y3584h8b5kak8j6md67czfrddcbzn69523jx4ri";
    message = ''
      CoreELEC's S7D device tree dtb.img is not distributed. Copy it from an S7D box and add it to the Nix store:
        scp root@coreelec.local:/flash/device_trees/s7d_s905x5m_xiaomi_3rd_gen.dtb dtb.img
        nix-store --add-fixed sha256 dtb.img
    '';
  };

  modulesFirmware = requireFile {
    name = "modules-firmware.tar.gz";
    sha256 = "06qg0s8x9734wacfqva1i7ii74axd0j4j8zqjzw7165iqi3jq45j";
    message = ''
      CoreELEC's /lib/modules and /lib/firmware archive is not distributed. Archive it from an S7D box and add it to the Nix store:
        ssh root@coreelec.local 'tar -C / -czhf - lib/modules lib/firmware 2>/dev/null' > modules-firmware.tar.gz
        nix-store --add-fixed sha256 modules-firmware.tar.gz
    '';
  };

  vframeDmabuf = requireFile {
    name = "vframe_dmabuf.ko";
    sha256 = "1kv5rl1v7qli98d2gnfa6izg06jkwkb2686vpx5iiv1vnlkpyc8i";
    message = ''
      Build vframe_dmabuf.ko and add it to the Nix store:
        nix-store --add-fixed sha256 vframe_dmabuf.ko
    '';
  };
}
