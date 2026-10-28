# `nix build`, the package (D103): crane with the toolchain of
# rust-toolchain.toml, libghostty-vt prebuilt by nix/ghostty.nix, the
# patched crates by vendor/patch-crates.sh. Two packages: `molf-server`, and
# `molf` — the window with that server beside it (D202).
{ pkgs, craneLib, self, ghostty, gpuiLibs, audioLibs }:
let
  inherit (pkgs) lib;
  isLinux = pkgs.stdenv.hostPlatform.isLinux;

  # Only what cargo reads: the manifests, the Rust sources, and the files the
  # crates embed with `include_str!`, `include_bytes!` and rust-embed (fonts,
  # catalogues, themes, keymaps, shell rc files, the default settings).
  # Tests, docs and research stay out, so editing them does not rebuild the
  # package. A new embedded file that is not listed here fails the build with
  # "couldn't read", which is the reminder to add it.
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      (craneLib.fileset.commonCargoSources ../crates)
      ../crates/molf/assets
      ../crates/molf/i18n
      ../crates/molf/themes
      ../crates/molf-server/shell
      ../crates/molf-keymap/keymaps
      ../crates/molf-settings/src/defaults
      ../crates/molf-server/i18n
      # The musl build's linker (spec/remote.md).
      ../.cargo/config.toml
      ../tools/build-id.rs
      # The Ghostty commit every terminal snapshot is headed by (ghostty-vt's
      # build.rs).
      ../vendor/ghostty.toml
    ];
  };

  # The crates.io crates built with patches of our own (D271), made by the
  # script the dev shell runs, from `.crate` files laid out as cargo's own
  # download cache so that it finds them without the network. Not in `src`:
  # crane would stub them like our own crates for the dependency build, and
  # they are dependencies.
  patchedCrates = pkgs.runCommand "molf-patched-crates" { } ''
    cp -r ${../vendor/patches} patches
    cp ${../vendor/patch-crates.sh} patch-crates.sh
    mkdir -p registry/cache/crates.io
    ${lib.concatStrings (lib.mapAttrsToList (name: pin: ''
      ln -s ${pkgs.fetchurl {
        url = "https://static.crates.io/crates/${name}/${name}-${pin.version}.crate";
        sha256 = pin.checksum;
      }} registry/cache/crates.io/${name}-${pin.version}.crate
    '') (builtins.fromTOML (builtins.readFile ../vendor/patches/crates.toml)))}
    CARGO_HOME="$PWD" bash patch-crates.sh
    mv crates "$out"
  '';

  version = (builtins.fromTOML (builtins.readFile ../Cargo.toml)).workspace.package.version;

  # The build's identifier (D204, tools/build-id.rs): the sandbox has no
  # `.git`, so the flake names the commit, as `git rev-parse --short=12`
  # would. A tree with changes has no commit to name; the hash of its source
  # stands in, so two different edits are two builds.
  buildId = if self ? rev then builtins.substring 0 12 self.rev
    else "dirty-" + builtins.substring 0 8 (builtins.hashString "sha256" self.narHash);

  commonArgs = {
    pname = "molf";
    inherit version src;
    # Where `[patch.crates-io]` looks, before cargo runs. Timestamps kept, so
    # the dependency build and the package see the same files and GPUI is
    # built once.
    postUnpack = ''
      mkdir -p "$sourceRoot/vendor"
      cp -r --preserve=timestamps ${patchedCrates} "$sourceRoot/vendor/crates"
      chmod -R u+w "$sourceRoot/vendor/crates"
    '';
    strictDeps = true;
    nativeBuildInputs = [ pkgs.pkg-config pkgs.rustPlatform.bindgenHook ];
    buildInputs = lib.optionals isLinux gpuiLibs ++ audioLibs;
    # `live` and `xtask` are development tools. One package per invocation:
    # cargo unifies the features of every package of one (D259), and the
    # window would get the daemon's HTTP client and TLS.
    cargoExtraArgs = "--locked -p molf";
    # The tests need a display and a bus (TS3); the plan's test command runs
    # them, not the package.
    doCheck = false;
    env = {
      # build.rs links the prebuilt library instead of running Zig.
      GHOSTTY_VT_LIB_DIR = "${ghostty.native.dev}/lib";
      MOLF_BUILD_ID = buildId;
    };
  };

  serverArgs = commonArgs // {
    pname = "molf-server";
    # The holder goes with the daemon: static like it, and found beside it
    # (holders.md, step 7).
    cargoExtraArgs = "--locked -p molf-server -p molf-hold";
  } // lib.optionalAttrs isLinux (let
    target = "${pkgs.stdenv.hostPlatform.parsed.cpu.name}-unknown-linux-musl";
    underscored = builtins.replaceStrings [ "-" ] [ "_" ] target;
  in {
    # Static, musl, baseline CPU — the same file that would go to a server
    # (spec/remote.md, D202). The C of `ring` is compiled and the whole
    # linked by the wrappers the dev shell uses (`.cargo/config.toml`), so no
    # nixpkgs cross stdenv is involved.
    nativeBuildInputs = [ pkgs.zig_0_16 ];
    buildInputs = [ ];
    CARGO_BUILD_TARGET = target;
    # The wrappers by store path rather than through `.cargo/config.toml`'s
    # relative ones: the dependencies are built from crane's stub of the
    # source, which has no `tools/`. An environment variable wins over
    # `[env]`.
    env = commonArgs.env // {
      GHOSTTY_VT_LIB_DIR = "${ghostty.musl.dev}/lib";
      "CC_${underscored}" = "${../tools/zig-cc}";
      "AR_${underscored}" = "${../tools/zig-ar}";
    };
    # `zig cc` wants a cache, and the sandbox's home is not writable.
    preBuild = ''
      export ZIG_GLOBAL_CACHE_DIR="$TMPDIR/zig-cache" ZIG_LOCAL_CACHE_DIR="$TMPDIR/zig-cache"
    '';
  });

  molf-server = craneLib.buildPackage (serverArgs // {
    # The dependencies alone, built once and kept until Cargo.lock moves.
    cargoArtifacts = craneLib.buildDepsOnly serverArgs;
    meta = {
      description = "molf's daemon: the sessions without a window";
      mainProgram = "molf-server";
      platforms = lib.platforms.linux ++ lib.platforms.darwin;
    };
  });

  molf = craneLib.buildPackage (commonArgs // {
    cargoArtifacts = craneLib.buildDepsOnly commonArgs;
    nativeBuildInputs = commonArgs.nativeBuildInputs ++ lib.optionals isLinux [ pkgs.imagemagick ];

    # The server lies beside the window: the window starts it from its own
    # directory (D202). Linux: the icon is kept once, at 1024px; the sizes a
    # desktop looks for are derived here rather than committed eight times.
    postInstall = ''
      install -Dm755 ${molf-server}/bin/molf-server "$out/bin/molf-server"
      install -Dm755 ${molf-server}/bin/molf-hold "$out/bin/molf-hold"
    '' + (if isLinux then ''
      for size in 16 24 32 48 64 128 256 512; do
        dir="$out/share/icons/hicolor/''${size}x''${size}/apps"
        mkdir -p "$dir"
        magick ${../assets/icon/molf.png} -resize "''${size}x''${size}" "$dir/molf.png"
      done
      install -Dm644 ${../assets/molf.desktop} "$out/share/applications/molf.desktop"
    '' else import ./macos-app.nix { inherit pkgs version; });

    # After the fixup hooks: the shrink step would otherwise drop the rpath
    # of a library the binary does not link, which is exactly the dlopened
    # ones. Linux only — macOS links the frameworks by name.
    #
    # macOS: the linker signs the window as `molf`, its file name, while the
    # bundle says `molf.app`; usernotificationsd then refuses every request
    # ("addRequest not allowed", wanting a private entitlement) and no agent
    # notification ever shows (measured on the laptop, 2026-10-27). Signed
    # again with the bundle's identifier, after fixup so that nothing touches
    # the file later. sigtool does not bind Info.plist; the identifier is all
    # the check reads. The tray's copy gets its own bundle's (D326).
    postFixup = if isLinux then ''
      patchelf --add-rpath "${lib.makeLibraryPath gpuiLibs}" "$out/bin/molf"
    '' else ''
      ${pkgs.darwin.sigtool}/bin/codesign --force --sign - --identifier molf.app \
        "$out/Applications/molf.app/Contents/MacOS/molf"
      ${pkgs.darwin.sigtool}/bin/codesign --force --sign - --identifier molf.app.tray \
        "$out/Applications/molf.app/Contents/Helpers/molf-tray.app/Contents/MacOS/molf"
    '';

    meta = {
      description = "Native terminal workspace for coding agents";
      mainProgram = "molf";
      platforms = lib.platforms.linux ++ lib.platforms.darwin;
    };
  });
in
{
  inherit molf molf-server;
}
