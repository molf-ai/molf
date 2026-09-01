{
  # Окружение своё у каждого исследования — причины в research/README.md.
  # Здесь нужен обычный набор GPUI плюс `xvfb`: часть вопросов про клавиши
  # («что достаётся терминалу») проверяется только на живом окне, а живое окно
  # не должно отбирать фокус у того, кто запускает замер.
  description = "molf · research/keymap — окружение (GPUI + виртуальный дисплей)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { nixpkgs, flake-utils, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };

        gpuiLibs = with pkgs; [
          wayland
          libxkbcommon
          libxcb
          libx11
          libxcursor
          vulkan-loader
          vulkan-headers
          fontconfig
          freetype
          openssl
        ];

        buildTools = with pkgs; [
          pkg-config
          cmake
          gcc
          xvfb
          jq
        ];
      in
      {
        devShells.default = pkgs.mkShell {
          packages = buildTools ++ gpuiLibs;

          env = {
            RUST_BACKTRACE = "1";
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath gpuiLibs;
          };

          shellHook = ''
            export PATH="$HOME/.cargo/bin:$PATH"
            echo "keymap: $(rustc --version 2>/dev/null || echo 'rustc не найден')"
          '';
        };
      });
}
