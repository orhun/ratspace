{
  description = "Ratspace — a terminal-first Wayland desktop";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      nixpkgs,
      crane,
      fenix,
      ...
    }:
    let
      eachSystem = nixpkgs.lib.genAttrs [
        "aarch64-linux"
        "x86_64-linux"
      ];
      perSystem = eachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          inherit (pkgs) lib;
          # Fenix's complete profile tracks nightly with all requested components available.
          inherit (fenix.packages.${system}.complete) withComponents;
          buildComponents = [
            "cargo"
            "rust-std"
            "rustc"
          ];
          devToolchain = withComponents (
            buildComponents
            ++ [
              "clippy"
              "rust-analyzer"
              "rust-src"
              "rustfmt"
            ]
          );
          craneFor = (crane.mkLib pkgs).overrideToolchain;
          craneLib = craneFor (withComponents buildComponents);
          buildLibs = with pkgs; [
            fontconfig
            libdrm
            libgbm
            libinput
            libxkbcommon
            pixman
            seatd
            udev
            wayland
          ];
          dlopenPath = lib.makeLibraryPath (
            with pkgs;
            [
              libglvnd
              libx11
              libxcb
              libxcursor
              libxi
              libxkbcommon
              wayland
            ]
          );
          # Ratspace reads i3bar JSON, which i3status cannot auto-detect here.
          statusConfig = pkgs.writeText "i3status.conf" ''
            general {
              output_format = "i3bar"
            }
            order += "load"
            order += "memory"
            order += "tztime local"
            tztime local {
              format = "%Y-%m-%d %H:%M"
            }
          '';
          statusCommand = pkgs.writeShellScriptBin "i3status" ''
            exec ${lib.getExe pkgs.i3status} -c ${statusConfig} "$@"
          '';
          cargoArgs = {
            pname = "ratspace";
            version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;
            # Both the default configuration and backend README are embedded at compile time.
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./crates
              ];
            };
            # The release binary supports direct TTY output alongside nested and headless modes.
            cargoExtraArgs = "--locked --features tty";
            nativeBuildInputs = [ pkgs.pkg-config ];
            buildInputs = buildLibs;
          };
          ratspace = craneLib.buildPackage (
            cargoArgs
            // {
              cargoArtifacts = craneLib.buildDepsOnly cargoArgs;
              nativeBuildInputs = cargoArgs.nativeBuildInputs ++ [
                pkgs.makeWrapper
                pkgs.patchelf
              ];
              nativeCheckInputs = [ pkgs.gitMinimal ];
              postPatch = ''
                # The recovery test runs sleep under the name "codex"; it needs a standalone binary.
                substituteInPlace crates/ratspace/tests/sessions/recovery.rs \
                  --replace-fail '"/bin/sleep"' '"${pkgs.coreutils.override { singleBinary = false; }}/bin/sleep"' \
                  --replace-fail '#!/bin/sh' '#!${pkgs.runtimeShell}'
                substituteInPlace crates/ratspace/tests/{headless,sessions}.rs \
                  --replace-fail '"/bin/sh"' '"${pkgs.runtimeShell}"'
              '';
              preCheck = ''
                # Integration tests run the unpatched Cargo binary.
                export LD_LIBRARY_PATH=${dlopenPath}
                export FONTCONFIG_FILE=${
                  pkgs.makeFontsConf { fontDirectories = [ pkgs.nerd-fonts.jetbrains-mono ]; }
                }
              '';
              postFixup = ''
                # Add dlopen paths after fixup prunes unused entries, without exporting
                # library paths to the shells and apps Ratspace starts.
                patchelf --add-rpath ${dlopenPath} "$out/bin/ratspace"
                wrapProgram "$out/bin/ratspace" --suffix PATH : ${lib.makeBinPath [ statusCommand ]}
              '';
              meta = {
                mainProgram = "ratspace";
                description = "Terminal-first Wayland desktop with a built-in multiplexer";
              };
            }
          );
          app = {
            type = "app";
            program = lib.getExe ratspace;
            meta.description = ratspace.meta.description;
          };
        in
        {
          packages = {
            inherit ratspace;
            default = ratspace;
          };
          apps = {
            ratspace = app;
            default = app;
          };
          devShells.default = (craneFor devToolchain).devShell {
            inputsFrom = [ ratspace ];
            packages = [ statusCommand ];
            LD_LIBRARY_PATH = dlopenPath;
            RUST_SRC_PATH = "${devToolchain}/lib/rustlib/src/rust/library";
          };
        }
      );
    in
    {
      packages = eachSystem (system: perSystem.${system}.packages);
      apps = eachSystem (system: perSystem.${system}.apps);
      devShells = eachSystem (system: perSystem.${system}.devShells);
      formatter = eachSystem (system: nixpkgs.legacyPackages.${system}.nixfmt);
    };
}
