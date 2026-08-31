{
  # Окружение своё у каждого исследования — причины в research/README.md.
  # Здесь к обычному набору GPUI добавлены три вещи, без которых нечего
  # мерить: `at-spi2-core` даёт шину доступности и её launcher, `dbus` —
  # изолированную сессию под неё (замер не должен трогать живой десктоп),
  # `xvfb` — виртуальный дисплей, чтобы окно не отбирало фокус.
  description = "molf · research/ui-automation — окружение (GPUI + шина доступности)";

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

          # Шина доступности и всё, чем её поднимают в изолированной сессии.
          at-spi2-core
          dbus
          xvfb
          imagemagick

          # Чтобы смотреть дерево руками, когда драйвер врёт.
          glib          # gdbus
          jq
        ];
      in
      {
        devShells.default = pkgs.mkShell {
          packages = buildTools ++ gpuiLibs;

          env = {
            RUST_BACKTRACE = "1";
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath gpuiLibs;
            # Путь до at-spi-bus-launcher: он лежит в libexec, а не в bin.
            MOLF_ATSPI_LIBEXEC = "${pkgs.at-spi2-core}/libexec";
          };

          shellHook = ''
            export PATH="$HOME/.cargo/bin:$PATH"
            echo "ui-automation: $(rustc --version 2>/dev/null || echo 'rustc не найден')"
          '';
        };
      });
}
