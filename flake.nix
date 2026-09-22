{
  # The one supported way to build molf (A14): Rust comes from rustup by the
  # pin in rust-toolchain.toml, everything else — Zig for libghostty-vt, the
  # GPUI system libraries, the virtual display and the accessibility bus the
  # live tests run under (TS3) — comes from here.
  description = "molf — native terminal workspace for coding agents";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { nixpkgs, flake-utils, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };
        gpuiLibs = with pkgs; [
          wayland libxkbcommon libxcb libx11 libxcursor
          vulkan-loader vulkan-headers fontconfig freetype openssl
        ];
        tools = with pkgs; [
          pkg-config cmake gcc jq git
          zig_0_16                       # libghostty-vt is built by build.rs (A11)
          at-spi2-core dbus xvfb         # live tests: bus, registry, display
          xdotool xmodmap imagemagick xclip      # synthetic input, screenshots, the clipboard
          hyperfine
        ];
      in {
        devShells.default = pkgs.mkShell {
          packages = tools ++ gpuiLibs ++ pkgs.lib.optionals pkgs.stdenv.isLinux [ pkgs.gdb ];
          env = {
            # No RUST_BACKTRACE here on purpose (A16): it multiplies the cost
            # of every error on a hot path by sixteen.
            # GPUI dlopens vulkan and wayland; pkg-config cannot help with that.
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath gpuiLibs;
            MOLF_ATSPI_LIBEXEC = "${pkgs.at-spi2-core}/libexec";
          };
          shellHook = ''
            export PATH="$HOME/.cargo/bin:$PATH"
          '';
        };
      });
}
