{
  # Окружение своё у каждого исследования — причины в research/README.md.
  # GPUI здесь не нужен: вопрос про то, что лежит на диске после `kill -9`.
  # `sqlite` в наборе — ради `bundled`-сборки rusqlite, которой нужен только
  # компилятор C, уже присутствующий.
  description = "molf · research/state — окружение (Rust без GPUI)";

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
            echo "state: $(rustc --version 2>/dev/null || echo 'rustc не найден')"
          '';
        };
      });
}
