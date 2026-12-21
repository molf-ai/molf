{
  # Two ways to build molf, one toolchain: `cargo build` in the dev
  # shell (nix/shell.nix) and `nix build`, the package (nix/package.nix), so
  # the tarball and the daemon are one build with one compiler. Both read
  # every pin from one file of the tree, and cargo needs no Nix to read them:
  # Rust from rust-toolchain.toml, Ghostty from vendor/ghostty.toml, the
  # patched crates from vendor/patches/crates.toml.
  description = "molf — native terminal workspace for coding agents";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    crane.url = "github:ipetkov/crane";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, flake-utils, crane, rust-overlay, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
          # The Android SDK is Google's and comes under Google's licence; the
          # phone client is built with it, and this is
          # the consent nix asks for before it fetches anything of it.
          config = {
            allowUnfree = true;
            android_sdk.accept_license = true;
          };
        };
        inherit (pkgs) lib;

        # What GPUI needs at link time and at run time. Vulkan and Wayland are
        # dlopened, so they must also be on the binary's rpath: the linker
        # never sees them and would not record them (Zed's package does the
        # same).
        gpuiLibs = with pkgs; [
          wayland libxkbcommon libxcb libx11 libxcursor
          vulkan-loader fontconfig freetype
        ];
        # The microphone: cpal's PipeWire host links libpipewire and
        # generates its bindings with bindgen at build time; ALSA is cpal's
        # fallback host and is always linked on Linux. On macOS the backend
        # is CoreAudio, in the SDK.
        audioLibs = lib.optionals pkgs.stdenv.hostPlatform.isLinux (with pkgs; [ alsa-lib pipewire ]);

        # rust-toolchain.toml is the one pin: rust-overlay reads it for the
        # package and for the dev shell on Linux, rustup reads it on macOS.
        rustToolchain = p: p.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
        craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;

        ghostty = import ./nix/ghostty.nix { inherit pkgs; };
        package = import ./nix/package.nix { inherit pkgs craneLib self ghostty gpuiLibs audioLibs; };
      in {
        packages = {
          default = package.molf;
          inherit (package) molf molf-server;
          libghostty-vt = ghostty.native;
        };

        devShells.default = import ./nix/shell.nix { inherit pkgs rustToolchain gpuiLibs audioLibs; };
      });
}
