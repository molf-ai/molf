# libghostty-vt for the package (D103), from the Ghostty commit pinned in
# vendor/ghostty.toml — the same pin vendor/fetch-ghostty.sh clones for cargo
# (D273). Ghostty ships the nix expression for its own library, zig cache
# included (build.zig.zon.nix), so the sandbox needs no network.
{ pkgs }:
let
  pin = builtins.fromTOML (builtins.readFile ../vendor/ghostty.toml);
  # A builtin fetcher, not fetchFromGitHub: the expression below is imported
  # from this tree, and from a derivation's output that would be an import
  # from derivation, built during evaluation.
  src = builtins.fetchTarball {
    url = "https://github.com/ghostty-org/ghostty/archive/${pin.rev}.tar.gz";
    sha256 = pin.hash;
  };
  # The same flags build.rs passes to `zig build`.
  native = pkgs.callPackage "${src}/nix/libghostty-vt.nix" {
    optimize = "ReleaseFast";
    revision = builtins.substring 0 7 pin.rev;
  };
in
{
  inherit native;
  # For the static server (plan/remote.md, D202): Ghostty's own expression
  # with Zig's target.
  musl = native.overrideAttrs (old: {
    zigBuildFlags = old.zigBuildFlags ++ [ "-Dtarget=${pkgs.stdenv.hostPlatform.parsed.cpu.name}-linux-musl" ];
  });
}
