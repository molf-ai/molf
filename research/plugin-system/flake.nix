{
  # One environment per research folder, never a shared one — the reasons are
  # in research/README.md. This one is the union of what the pieces being
  # assembled needed on their own: the GPUI system libraries, Zig 0.16 for a
  # fresh libghostty-vt when the prebuilt one is not there, and the virtual
  # display plus accessibility bus that the tests run under.
  description = "molf · research/plugin-system — environment (Rust + GPUI + virtual display), plugin runtime and multi-window lab";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { nixpkgs, flake-utils, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };
        gpuiLibs = pkgs.lib.optionals pkgs.stdenv.isLinux (with pkgs; [
          wayland libxkbcommon libxcb libx11 libxcursor
          vulkan-loader vulkan-headers fontconfig freetype openssl
        ]);
        tools = (with pkgs; [
          pkg-config cmake jq git python3
          zig_0_16                       # libghostty-vt from the clone in references/
        ]) ++ pkgs.lib.optionals pkgs.stdenv.isLinux (with pkgs; [
          gcc
          at-spi2-core dbus xvfb         # live tests: bus, registry, display
          xdotool imagemagick            # synthetic input and screenshots
          hyperfine
        ]);
      in {
        devShells.default = pkgs.mkShell {
          packages = tools ++ gpuiLibs;
          env = {
            RUST_BACKTRACE = "0";
          } // pkgs.lib.optionalAttrs pkgs.stdenv.isLinux {
            # GPUI dlopens vulkan and wayland; pkg-config cannot help with that.
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath gpuiLibs;
            MOLF_ATSPI_LIBEXEC = "${pkgs.at-spi2-core}/libexec";
          };
          shellHook = ''
            export PATH="$HOME/.cargo/bin:$PATH"
            echo "plugin-system: $(rustc --version 2>/dev/null || echo 'rustc missing'), zig $(zig version)"
          '';
        };
      });
}
