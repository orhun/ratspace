{
  description = "Ratspace: your terminals and apps, together in one space";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      # Newer nixpkgs moved the X11 libraries to the top level; older ones keep them under `xorg`.
      x11 = pkgs: {
        libX11 = pkgs.libx11 or pkgs.xorg.libX11;
        libXcursor = pkgs.libxcursor or pkgs.xorg.libXcursor;
        libXi = pkgs.libxi or pkgs.xorg.libXi;
        libxcb = pkgs.libxcb or pkgs.xorg.libxcb;
      };

      # Linked at build time (`--features tty`).
      linkedLibs = pkgs: [
        pkgs.fontconfig
        pkgs.libgbm
        pkgs.libinput
        pkgs.libxkbcommon
        pkgs.seatd # libseat
        pkgs.udev
        pkgs.sqlite # nixpkgs builds rusqlite against the system SQLite, not its bundled copy
      ];

      # Opened at runtime with dlopen (EGL, Wayland, and winit's X11 backend), so the binary
      # never links them. They go on the executable's RUNPATH, which dlopen searches, rather
      # than LD_LIBRARY_PATH, which would leak into every terminal and app Ratspace starts.
      dlopenLibs =
        pkgs:
        let
          x = x11 pkgs;
        in
        [
          pkgs.libglvnd # libEGL.so.1
          pkgs.wayland # libwayland-{client,server,egl}
          pkgs.libxkbcommon # libxkbcommon-x11
          x.libX11 # libX11, libX11-xcb
          x.libXcursor
          x.libXi
          x.libxcb
        ];
    in
    {
      packages = forAllSystems (pkgs: {
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.ratspace;

        ratspace = pkgs.rustPlatform.buildRustPackage {
          pname = "ratspace";
          version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;

          src = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./crates
            ];
          };
          cargoLock.lockFile = ./Cargo.lock;

          cargoBuildFlags = [ "--package=ratspace" ];
          cargoTestFlags = [ "--package=ratspace" ];
          buildFeatures = [ "tty" ];

          nativeBuildInputs = [ pkgs.pkg-config ];
          nativeCheckInputs = [ pkgs.git ]; # the explorer tests run `git`
          buildInputs = linkedLibs pkgs ++ [ pkgs.wayland ];

          postFixup = ''
            patchelf --add-rpath ${pkgs.lib.makeLibraryPath (dlopenLibs pkgs)} $out/bin/ratspace
          '';

          meta = {
            description = "Terminal-first desktop environment with a built-in multiplexer";
            homepage = "https://ratspace.io";
            license = with pkgs.lib.licenses; [
              mit
              asl20
            ];
            mainProgram = "ratspace";
            platforms = systems;
          };
        };
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.ratspace ];
          packages = [
            pkgs.cargo
            pkgs.clippy
            pkgs.rust-analyzer
            pkgs.rustfmt
          ];
          # `cargo run` binaries are not patched, so point them at the dlopen'd libraries here.
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (dlopenLibs pkgs);
        };
      });
    };
}
