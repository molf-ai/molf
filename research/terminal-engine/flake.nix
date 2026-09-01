{
  # Окружение своё у каждого исследования — причины в research/README.md.
  # Здесь три слоя сразу: Rust для бенча, zig 0.16 (версия из
  # `minimum_zig_version` клона ghostty) для сборки libghostty-vt, и обычный
  # набор системных библиотек GPUI — потому что вопрос «тот ли движок» в конце
  # концов проверяется терминалом в настоящем окне, а не только замерами.
  description = "molf · research/terminal-engine — окружение (Rust + Zig 0.16 + GPUI)";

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
          pkg-config cmake gcc jq
          zig_0_16          # сборка libghostty-vt из клона в references/
          util-linux        # script(1) — запись реальных потоков в корпус
          hyperfine
          xvfb-run xdotool imagemagick   # окно на виртуальном дисплее и снимок с него
        ];
      in {
        devShells.default = pkgs.mkShell {
          packages = tools ++ gpuiLibs;
          env = {
            RUST_BACKTRACE = "1";
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath gpuiLibs;
          };
          shellHook = ''
            export PATH="$HOME/.cargo/bin:$PATH"
            echo "terminal-engine: $(rustc --version 2>/dev/null || echo 'rustc не найден'), zig $(zig version)"
          '';
        };
      });
}
