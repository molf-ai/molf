{
  # Окружение своё у каждого исследования — причины в research/README.md.
  # Здесь GPUI не нужен вовсе: вопрос про файлы на диске, а не про окно, и
  # поэтому цикл «поправил — проверил» тут секунды, а не минуты.
  description = "molf · research/settings — окружение (Rust без GPUI)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { nixpkgs, flake-utils, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let pkgs = import nixpkgs { inherit system; };
      in {
        devShells.default = pkgs.mkShell {
          packages = with pkgs; [ pkg-config gcc jq ];
          env.RUST_BACKTRACE = "1";
          shellHook = ''
            export PATH="$HOME/.cargo/bin:$PATH"
            echo "settings: $(rustc --version 2>/dev/null || echo 'rustc не найден')"
          '';
        };
      });
}
