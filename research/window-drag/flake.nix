{
  # Окружение своё у каждого исследования — причины в research/README.md.
  # К обычному набору GPUI добавлены две вещи: `xvfb` — виртуальный дисплей,
  # чтобы окна не отбирали фокус у того, кто запускает замер, и `xdotool` —
  # синтетическая мышь: вопрос исследования весь про перетаскивание, а руками
  # его не воспроизвести дважды одинаково.
  description = "molf · research/window-drag — окружение (GPUI + виртуальный дисплей + синтетическая мышь)";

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
        buildTools = with pkgs; [ pkg-config cmake gcc xvfb xdotool jq ];
      in {
        devShells.default = pkgs.mkShell {
          packages = buildTools ++ gpuiLibs;
          env = {
            RUST_BACKTRACE = "1";
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath gpuiLibs;
          };
          shellHook = ''
            export PATH="$HOME/.cargo/bin:$PATH"
            echo "window-drag: $(rustc --version 2>/dev/null || echo 'rustc не найден')"
          '';
        };
      });
}
