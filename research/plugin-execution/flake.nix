{
  # One environment per research folder, never a shared one — the reasons are
  # in research/README.md. This one is deliberately small: the spikes here are
  # wasmtime hosts and wasip2 guests, no GPUI. lld is what the wasix and TLS
  # experiments needed on NixOS; clang is only for `ring`, which we proved
  # does not build for wasm without a WASI sysroot anyway.
  description = "molf · research/plugin-execution — wasmtime 48 hosts and wasip2 guests";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { nixpkgs, flake-utils, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let pkgs = import nixpkgs { inherit system; }; in {
        devShells.default = pkgs.mkShell {
          packages = with pkgs; [ pkg-config cmake jq git python3 lld hyperfine ]
            ++ pkgs.lib.optionals pkgs.stdenv.isLinux [ pkgs.gcc ];
          shellHook = ''
            export PATH="$HOME/.cargo/bin:$PATH"
            echo "plugin-execution: $(rustc --version 2>/dev/null || echo 'rustc missing')"
          '';
        };
      });
}
