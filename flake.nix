{
  description = "Lumen: a small Kodi replacement for CoreELEC boxes (Rust server and hardware player, React UI)";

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
          # What the Rust build needs: the workspace, the fixture of the demuxer tests and the GLSL of the glass, which lumon-shell includes.
          rustSource = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./crates ./third_party ./ui/src/shaders ];
          };

          # The box is an aarch64 Linux machine; every other host cross-compiles for it.
          target = if system == "aarch64-linux" then pkgs else pkgs.pkgsCross.aarch64-multiplatform;

          ui = pkgs.buildNpmPackage {
            pname = "lumen-ui";
            version = "0.1.0";
            src = lib.fileset.toSource {
              root = ./ui;
              fileset = lib.fileset.difference ./ui (lib.fileset.unions [
                (lib.fileset.maybeMissing ./ui/node_modules)
                (lib.fileset.maybeMissing ./ui/dist)
              ]);
            };
            npmDepsHash = "sha256-JzY6hZXMkpvBHGY44Oo2VAcGbK4cy9D+GXdEDHtNgmk=";
            installPhase = ''
              runHook preInstall
              cp -r dist $out
              runHook postInstall
            '';
          };

          # lumen-server and aml-play for the box. The binaries ask for the system loader of the
          # box (/lib/ld-linux-aarch64.so.1) instead of a Nix store path, and libamcodec is
          # loaded at run time from the box, so nothing else has to be installed there.
          server = target.rustPlatform.buildRustPackage {
            pname = "lumen-rust";
            version = "0.1.0";
            src = rustSource;
            cargoLock.lockFile = ./Cargo.lock;
            cargoBuildFlags = [ "--package" "lumen-server" "--package" "aml" "--package" "lumon-shell-ultralight" "--package" "lumon-shell" "--package" "vframe-cap" "--package" "vframe-gl" ];
            doCheck = false; # the tests run natively, see checks.rust-tests
            nativeBuildInputs = [ pkgs.patchelf ];
            postFixup = ''
              for bin in $out/bin/*; do
                patchelf --set-interpreter /lib/ld-linux-aarch64.so.1 --remove-rpath "$bin"
              done
            '';
          };

          player = pkgs.runCommand "lumen-player" { } ''
            mkdir -p $out/bin $out/share/lumen
            cp ${server}/bin/* $out/bin/
            cp -r ${ui} $out/share/lumen/web
          '';
        in
        {
          packages = {
            inherit ui server player;
            default = player;
          };

          # The Rust tests run on the build host; the demuxer and the Jellyfin client need no hardware.
          checks = {
            inherit ui;
          } // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            rust-tests = pkgs.rustPlatform.buildRustPackage {
              pname = "lumen-rust-tests";
              version = "0.1.0";
              src = rustSource;
              cargoLock.lockFile = ./Cargo.lock;
              doCheck = true;
            };
          };

          devShells.default = pkgs.mkShell {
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

          formatter = pkgs.nixpkgs-fmt;
        };
    });
}
