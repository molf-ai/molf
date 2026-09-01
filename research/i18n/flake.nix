{
  # Окружение своё у каждого исследования — причины в research/README.md.
  # Здесь GPUI не нужен вовсе: вопрос про файлы на диске, а не про окно, и
  # поэтому цикл «поправил — проверил» тут секунды, а не минуты.
  description = "molf · research/i18n — окружение (Rust + gettext-инструменты)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { nixpkgs, flake-utils, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let pkgs = import nixpkgs { inherit system; };
      in {
        devShells.default = pkgs.mkShell {
          # `gettext` здесь ради самого измерения: вопрос был в том, извлекает ли
          # `xgettext` строки из Rust, и ответ должен быть воспроизводим.
          packages = with pkgs; [ pkg-config gcc jq gettext ];
          env.RUST_BACKTRACE = "1";
          shellHook = ''
            export PATH="$HOME/.cargo/bin:$PATH"
            echo "i18n: $(rustc --version 2>/dev/null || echo 'rustc не найден')"
          '';
        };
      });
}
