{
  description = "Lumon: a small Kodi replacement for CoreELEC boxes (Rust server and hardware player, React UI)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
    flake-parts.inputs.nixpkgs-lib.follows = "nixpkgs";
  };

  outputs = inputs@{ flake-parts, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } ({ lib, ... }: {
      systems = [ "aarch64-darwin" "x86_64-darwin" "aarch64-linux" "x86_64-linux" ];

      perSystem = { pkgs, system, ... }:
        let
          # What the Rust build needs: the workspace and the SkSL shaders included by lumon-shell.
          rustSource = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./crates ./ui/src/shaders ];
          };
          cargoLock = {
            lockFile = ./Cargo.lock;
            outputHashes."matroska-demuxer-0.8.1" = "sha256-xifmEUjB5+9EL7S3OE90ZUios4lBhz+BzxX5onvadm8=";
          };

          # The box is an aarch64 Linux machine; every other host cross-compiles for it.
          target = if system == "aarch64-linux" then pkgs else pkgs.pkgsCross.aarch64-multiplatform;

          ui = pkgs.buildNpmPackage {
            pname = "lumon-ui";
            version = "0.1.0";
            src = lib.fileset.toSource {
              root = ./ui;
              fileset = lib.fileset.difference ./ui (lib.fileset.unions [
                (lib.fileset.maybeMissing ./ui/node_modules)
                (lib.fileset.maybeMissing ./ui/dist)
              ]);
            };
            npmDepsHash = "sha256-72LvDzJhlyqsa9uDRKsNNoZcjlAtNmXAxNgXqqPygkg=";
            installPhase = ''
              runHook preInstall
              cp -r dist $out
              runHook postInstall
            '';
          };

          # lumon-server and aml-play for the box. The binaries ask for the system loader of the
          # box (/lib/ld-linux-aarch64.so.1) instead of a Nix store path, and libamcodec is
          # loaded at run time from the box, so nothing else has to be installed there.
          server = target.rustPlatform.buildRustPackage {
            pname = "lumon-rust";
            version = "0.1.0";
            src = rustSource;
            inherit cargoLock;
            cargoBuildFlags = [ "--package" "lumon-server" "--package" "aml" "--package" "lumon-shell-ultralight" "--package" "lumon-shell" "--package" "vframe-cap" "--package" "vframe-gl" ];
            doCheck = false; # the tests run natively, see checks.rust-tests
            nativeBuildInputs = [ pkgs.patchelf ];
            postFixup = ''
              for bin in $out/bin/*; do
                patchelf --set-interpreter /lib/ld-linux-aarch64.so.1 --remove-rpath "$bin"
              done
            '';
          };

          # WPE WebKit with the lumon-glass patches, the Mali userspace of the box and the shell on top of them: packages of the Nix route
          # (docs/webkit-glass.md). Only for aarch64 Linux; other hosts build them through a Linux builder.
          webkitPatches = map (name: ./tools/webkit/patches + "/${name}") [
            "0001-filter-operation-lumon-glass.patch"
            "0002-css-lumon-glass-function.patch"
            "0003-skia-lumon-glass-backdrop-filter.patch"
            "0004-skia-lumon-video-backdrop.patch"
            "0005-wpe-drm-wait-rendering-fence.patch"
            "0006-wpe-drm-1080p-osd-scale.patch"
            "0007-wpe-prefer-afbc-modifier.patch"
            "0008-wpe-drm-live-modeset.patch"
          ];
          pkgsNix = import inputs.nixpkgs {
            inherit system;
            config.allowUnfreePredicate = pkg: builtins.elem (lib.getName pkg) [
              "coreelec-s7d-vendor"
              "mali-g310"
              "libamcodec"
            ];
          };
          nixRoute =
            if system != "aarch64-linux" then { packages = { }; devShells = { }; } else
            let
              # `tools/nix/linux-builder.sh cached-build` sets LUMON_CCACHE_DIR (the cache of the incremental build in the Docker volume);
              # evaluation stays pure without it, so the release build of the flake does not depend on the builder.
              ccacheDir = let dir = builtins.getEnv "LUMON_CCACHE_DIR"; in if dir == "" then null else dir;
              coreelecVendor = pkgsNix.callPackage ./nix/coreelec-s7d-vendor.nix { };
              mali-g310 = pkgsNix.callPackage ./nix/mali-g310.nix { inherit coreelecVendor; };
              libamcodec = pkgsNix.callPackage ./nix/libamcodec.nix { };
              # libepoxy opens libEGL.so.1 by the path it was built with: the vendor library of the box
              libepoxy = pkgsNix.libepoxy.overrideAttrs (_: {
                doCheck = false;
                env.NIX_CFLAGS_COMPILE = ''-DLIBGL_PATH="${mali-g310}/lib"'';
              });
              mkWebkit = { patches, ccacheDir ? null, precompiledHeaders ? true }: pkgsNix.callPackage ./nix/wpewebkit.nix {
                inherit libepoxy patches ccacheDir precompiledHeaders;
                lumonGlassSksl = if patches == [ ] then null else ./ui/src/shaders/glass.sksl;
                lumonVframeSksl = if patches == [ ] then null else ./ui/src/shaders/vframe.sksl;
              };
              wpewebkit-glass = mkWebkit { patches = webkitPatches; inherit ccacheDir; precompiledHeaders = ccacheDir == null; };
              lumon-shell-nix = pkgsNix.callPackage ./nix/lumon-shell.nix {
                inherit mali-g310 rustSource;
                wpewebkit = wpewebkit-glass;
              };
              lumon-server-nix = pkgsNix.callPackage ./nix/lumon-server.nix {
                inherit libamcodec rustSource;
                lumon-ui = ui;
              };
              lumon-nixos = inputs.nixpkgs.lib.nixosSystem {
                system = "aarch64-linux";
                specialArgs = {
                  lumonServer = lumon-server-nix;
                  lumonShell = lumon-shell-nix;
                  lumonUi = ui;
                };
                modules = [
                  ./nix/nixos/configuration.nix
                ];
              };
              lumon-usb-image = pkgsNix.callPackage ./nix/nixos/usb-image.nix {
                toplevel = lumon-nixos.config.system.build.toplevel;
                vendorKernel = "${coreelecVendor}/kernel.img";
                vendorDtb = "${coreelecVendor}/dtb.img";
                vendorModulesFirmware = "${coreelecVendor}/modules-firmware.tar.gz";
              };
              # coreutils for /usr/bin/env, which the supervisor of the box runs in its root file system
              closure = pkgsNix.closureInfo { rootPaths = [ lumon-shell-nix pkgsNix.coreutils ]; };
              wpewebkit-plain = mkWebkit { patches = [ ]; };
            in
            {
              packages = {
                inherit mali-g310 libamcodec wpewebkit-glass wpewebkit-plain lumon-shell-nix lumon-server-nix lumon-usb-image;
                # The closure of the shell as a tarball with the store paths under nix/store, to unpack into a directory of the box and
                # run in a chroot (tools/webkit/deploy-nix-closure.sh).
                lumon-wpe-closure = pkgsNix.runCommand "lumon-wpe-closure" { nativeBuildInputs = [ pkgsNix.gzip pkgsNix.gnutar ]; } ''
                  mkdir -p $out
                  tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -C / \
                    -cf - $(sed 's|^/||' ${closure}/store-paths) | gzip -9n > $out/lumon-wpe.tar.gz
                  cp ${closure}/store-paths $out/store-paths
                  echo ${lumon-shell-nix} > $out/shell
                  echo ${pkgsNix.coreutils} > $out/coreutils
                '';
              };

              # The environment of the incremental WebKit build (tools/webkit/dev-build.sh, `tools/nix/linux-builder.sh dev`): the derivation
              # of wpewebkit-glass with its phases not run, so the compiler, the hooks (separate debug info among them), the inputs, the
              # patches and `cmakeFlags` are the ones of the release build, and the compiles go through ccache in the volume of the builder.
              # Linking uses lld for faster rebuilds; the release package keeps GNU ld.
              devShells.webkit = (mkWebkit { patches = webkitPatches; ccacheDir = "/work/ccache"; }).overrideAttrs (old: {
                nativeBuildInputs = old.nativeBuildInputs ++ (with pkgsNix; [
                  gdb
                  git
                  gnutar
                  gzip
                  llvmPackages.bintools
                  patchelf
                  strace
                  xz
                ]);
                cmakeFlags = old.cmakeFlags ++ [
                  "-DCMAKE_EXE_LINKER_FLAGS=-fuse-ld=lld"
                  "-DCMAKE_SHARED_LINKER_FLAGS=-fuse-ld=lld"
                  "-DCMAKE_MODULE_LINKER_FLAGS=-fuse-ld=lld"
                ];
              });
            };

          player = pkgs.runCommand "lumon-tv" { } ''
            mkdir -p $out/bin $out/share/lumon
            cp ${server}/bin/* $out/bin/
            cp -r ${ui} $out/share/lumon/web
          '';
        in
        {
          packages = {
            inherit ui server player;
            default = player;
          } // nixRoute.packages;

          # The Rust tests run on the build host; the demuxer and the Jellyfin client need no hardware.
          checks = {
            inherit ui;
          } // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            rust-tests = pkgs.rustPlatform.buildRustPackage {
              pname = "lumon-rust-tests";
              version = "0.1.0";
              src = rustSource;
              inherit cargoLock;
              doCheck = true;
            };
          };

          devShells = nixRoute.devShells // {
            default = pkgs.mkShell {
              packages = [
                pkgs.cargo
                pkgs.rustc
                pkgs.clippy
                pkgs.rustfmt
                pkgs.rust-analyzer
                pkgs.rust-bindgen # tools/gen-aml-bindings.sh
                pkgs.nodejs
                (pkgs.python3.withPackages (ps: [ ps.numpy ps.pillow ])) # tools/wpe/render_check.py
                pkgs.openssh # tools/wpe/run-on-box.sh
                pkgs.ffmpeg # test clips
                pkgs.mkvtoolnix
              ] ++ lib.optional pkgs.stdenv.hostPlatform.isDarwin pkgs.libiconv;
              LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
              RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
            };
          };

          formatter = pkgs.nixpkgs-fmt;
        };

      flake = {
        nixosModules = {
          lumon = import ./nix/nixos/module.nix;
          default = import ./nix/nixos/module.nix;
        };

        lib = {
          # Overlay a directory of optional logo SVGs/PNGs onto a built lumon-ui package without rebuilding Vite.
          mkUiWithLogos = pkgs: uiPkg: logosDir:
            pkgs.runCommand "lumon-ui-with-logos" { } ''
              cp -r ${uiPkg} $out
              chmod -R u+w $out
              mkdir -p $out/logos
              cp -r ${logosDir}/. $out/logos/
            '';

          # Build a complete, ready-to-flash aarch64-linux USB image ($out/lumon-s7d-usb.img)
          # purely through Nix, with generic extension points (extraModules, extraLogos, extraBootFiles).
          mkLumonUsbImage =
            { pkgs ? import inputs.nixpkgs {
                system = "aarch64-linux";
                config.allowUnfreePredicate = pkg: builtins.elem (lib.getName pkg) [
                  "coreelec-s7d-vendor"
                  "mali-g310"
                  "libamcodec"
                ];
              }
            , lumonServer ? inputs.self.packages.aarch64-linux.lumon-server-nix
            , lumonShell ? inputs.self.packages.aarch64-linux.lumon-shell-nix
            , lumonUi ? inputs.self.packages.aarch64-linux.ui
            , extraLogos ? null
            , extraModules ? [ ]
            , extraBootFiles ? { }
            , vendorKernel ? null
            , vendorDtb ? null
            , vendorModulesFirmware ? null
            , vframeDmabufKo ? null
            }:
            let
              coreelecVendor = pkgs.callPackage ./nix/coreelec-s7d-vendor.nix { };
              sys = inputs.nixpkgs.lib.nixosSystem {
                system = "aarch64-linux";
                specialArgs = {
                  inherit lumonServer lumonShell lumonUi;
                };
                modules = [
                  ./nix/nixos/configuration.nix
                  ({ lib, ... }: lib.mkIf (extraLogos != null) {
                    services.lumon.extraLogos = extraLogos;
                  })
                ] ++ extraModules;
              };
            in
            pkgs.callPackage ./nix/nixos/usb-image.nix {
              toplevel = sys.config.system.build.toplevel;
              vendorKernel = if vendorKernel != null then vendorKernel else "${coreelecVendor}/kernel.img";
              vendorDtb = if vendorDtb != null then vendorDtb else "${coreelecVendor}/dtb.img";
              vendorModulesFirmware = if vendorModulesFirmware != null then vendorModulesFirmware else "${coreelecVendor}/modules-firmware.tar.gz";
              inherit vframeDmabufKo extraBootFiles;
            };
        };
      };
    });
}
