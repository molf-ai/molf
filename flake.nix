{
  # Two ways to build molf, one toolchain (A14): `cargo build` in the dev
  # shell — Rust comes from rustup by the pin in rust-toolchain.toml, Zig
  # builds libghostty-vt from vendor/ghostty (A11), the GPUI system libraries,
  # the virtual display and the accessibility bus the live tests run under
  # (TS3) come from here — and `nix build`, the package (D103): crane with the
  # same rust-toolchain.toml through rust-overlay, libghostty-vt from Ghostty's
  # own nix expression at the same commit, so the tarball and the daemon are
  # one build with one compiler.
  description = "molf — native terminal workspace for coding agents";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    crane.url = "github:ipetkov/crane";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # The Ghostty tree libghostty-vt is built from. The same commit as PIN in
    # vendor/fetch-ghostty.sh (D82): the script serves the dev shell, this
    # input serves the package, and the two move together. Not a flake — only
    # nix/libghostty-vt.nix and the zig cache next to it are used.
    ghostty = {
      url = "github:ghostty-org/ghostty/76e568b475fe88f5506be33ad1a684f3c1eae85e";
      flake = false;
    };
  };

  outputs = { self, nixpkgs, flake-utils, crane, rust-overlay, ghostty, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
          # The Android SDK is Google's and comes under Google's licence; the
          # phone client (plan/mobile.md, MB-0) is built with it, and this is
          # the consent nix asks for before it fetches anything of it.
          config = {
            allowUnfree = true;
            android_sdk.accept_license = true;
          };
        };
        inherit (pkgs) lib;

        # What GPUI needs at link time and at run time. Vulkan and Wayland are
        # dlopened, so they must also be on the binary's rpath: the linker
        # never sees them and would not record them (Zed's package does the
        # same).
        gpuiLibs = with pkgs; [
          wayland libxkbcommon libxcb libx11 libxcursor
          vulkan-loader fontconfig freetype
        ];
        isLinux = pkgs.stdenv.hostPlatform.isLinux;
        isDarwin = pkgs.stdenv.hostPlatform.isDarwin;
        # The microphone (V3): cpal's PipeWire host links libpipewire and
        # generates its bindings with bindgen at build time; ALSA is cpal's
        # fallback host and is always linked on Linux. On macOS the backend
        # is CoreAudio, in the SDK.
        audioLibs = lib.optionals isLinux (with pkgs; [ alsa-lib pipewire ]);
        # What both systems build with; the rest of the shell is Linux's:
        # GPUI's libraries, the live layer's display and bus, the phone's SDK.
        # On macOS the compiler and the SDK are Xcode's own, and the tray, the
        # window and the daemon are checked by hand (spec/testing.md, TS9).
        tools = with pkgs; [
          pkg-config cmake jq git
          zig_0_16                       # libghostty-vt is built by build.rs (A11)
          hyperfine
        ] ++ lib.optionals isLinux [
          gcc vulkan-headers
          at-spi2-core dbus xvfb         # live tests: bus, registry, display
          xdotool xmodmap imagemagick xclip      # synthetic input, screenshots, the clipboard
          openssh                        # live `remote`: an sshd of the test's own (plan/remote.md)
          qemu_kvm xorriso               # the Windows stand (plan/windows.md, `cargo xtask windows-image`)
          cargo-xwin xwinTools           # `cargo xwin check --target x86_64-pc-windows-msvc`
        ];
        # What cargo-xwin calls for the C in the dependencies, and nothing
        # else of LLVM: a whole unwrapped clang on the path would shadow the
        # dev shell's `cc` and `cpp`, which know where nix keeps the headers.
        xwinTools = pkgs.runCommand "xwin-tools" { } ''
          mkdir -p $out/bin
          ln -s ${pkgs.llvmPackages.clang-unwrapped}/bin/clang-cl $out/bin/clang-cl
          ln -s ${pkgs.llvmPackages.lld}/bin/lld-link $out/bin/lld-link
          ln -s ${pkgs.llvmPackages.llvm}/bin/llvm-lib $out/bin/llvm-lib
          ln -s ${pkgs.llvmPackages.llvm}/bin/llvm-rc $out/bin/llvm-rc
        '';

        # The phone (plan/mobile.md, MB-0): one SDK composition with the NDK
        # `cargo-ndk` links against, the platform the app targets, and a
        # headless emulator with a system image of the same platform for
        # the live layer. Everything Google ships as a binary is patched by
        # androidenv to run on NixOS, which the plain downloads do not.
        android = pkgs.androidenv.composeAndroidPackages {
          platformVersions = [ "36" ];
          buildToolsVersions = [ "36.0.0" ];
          includeNDK = true;
          includeCmake = false;
          includeEmulator = true;
          includeSystemImages = true;
          systemImageTypes = [ "google_apis" ];
          abiVersions = [ "x86_64" ];
        };
        androidSdk = android.androidsdk;
        androidHome = "${androidSdk}/libexec/android-sdk";
        androidTools = with pkgs; [
          androidSdk
          jdk21
          gradle                         # AGP wants a Gradle the wrapper would download; nixpkgs' serves instead
          cargo-ndk                      # the .so for arm64-v8a and x86_64
        ];

        # rust-toolchain.toml is the one pin: rustup reads it in the dev
        # shell, rust-overlay reads it here.
        craneLib = (crane.mkLib pkgs).overrideToolchain
          (p: p.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml);

        # Ghostty ships the nix expression for its own library, zig cache
        # included (build.zig.zon.nix), so the sandbox needs no network. The
        # same flags build.rs passes to `zig build`.
        libghostty-vt = pkgs.callPackage "${ghostty}/nix/libghostty-vt.nix" {
          optimize = "ReleaseFast";
          revision = ghostty.shortRev;
        };

        # Only what cargo reads: the manifests, the Rust sources, and the
        # files the crates embed with `include_str!`, `include_bytes!` and
        # rust-embed (fonts, catalogues, themes, keymaps, shell rc files, the
        # default settings). Tests, docs and research stay out, so editing
        # them does not rebuild the package. A new embedded file that is not
        # listed here fails the build with "couldn't read", which is the
        # reminder to add it.
        src = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            (craneLib.fileset.commonCargoSources ./crates)
            ./crates/molf/assets
            ./crates/molf/i18n
            ./crates/molf/themes
            ./crates/molf-server/shell
            ./crates/molf-keymap/keymaps
            ./crates/molf-settings/src/defaults
            ./crates/molf-server/i18n
            # The musl build's linker (plan/remote.md).
            ./.cargo/config.toml
            ./tools/build-id.rs
          ];
        };

        # The crates.io crates built with patches of our own (D271): the same
        # `.crate`, pin and patches vendor/patch-crates.sh takes for the dev
        # shell, put where `[patch.crates-io]` looks before cargo runs. Not in
        # `src`: crane would stub them like our own crates for the dependency
        # build, and they are dependencies. Timestamps kept, so the dependency
        # build and the package see the same files and GPUI is built once.
        patchedCrates = lib.mapAttrs (name: pin:
          (craneLib.downloadCargoPackage {
            inherit name;
            inherit (pin) version checksum;
            source = "registry+https://github.com/rust-lang/crates.io-index";
          }).overrideAttrs (_: {
            patches = lib.filter (lib.hasSuffix ".patch")
              (lib.filesystem.listFilesRecursive (./vendor/patches + "/${name}"));
            postPatch = "cat ${./vendor/patches/lints.toml} >> Cargo.toml";
          })) (builtins.fromTOML (builtins.readFile ./vendor/patches/crates.toml));
        withPatchedCrates = lib.concatStrings (lib.mapAttrsToList (name: crate: ''
          mkdir -p "$sourceRoot/vendor/crates"
          cp -r --preserve=timestamps ${crate} "$sourceRoot/vendor/crates/${name}"
          chmod -R u+w "$sourceRoot/vendor/crates/${name}"
        '') patchedCrates);

        version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;

        # The build's identifier (D204, tools/build-id.rs): the sandbox has no
        # `.git`, so the flake names the commit, as `git rev-parse --short=12`
        # would. A tree with changes has no commit to name; the hash of its
        # source stands in, so two different edits are two builds.
        buildId = if self ? rev then builtins.substring 0 12 self.rev
          else "dirty-" + builtins.substring 0 8 (builtins.hashString "sha256" self.narHash);

        commonArgs = {
          pname = "molf";
          inherit version src;
          postUnpack = withPatchedCrates;
          strictDeps = true;
          nativeBuildInputs = [ pkgs.pkg-config pkgs.rustPlatform.bindgenHook ];
          buildInputs = lib.optionals isLinux gpuiLibs ++ audioLibs;
          # The window, and on macOS the server beside it; on Linux the server
          # is the static build below. `live` and `xtask` are development
          # tools.
          cargoExtraArgs = "--locked -p molf" + lib.optionalString isDarwin " -p molf-server";
          # The tests need a display and a bus (TS3); the plan's test command
          # runs them, not the package.
          doCheck = false;
          # build.rs links the prebuilt library instead of running Zig.
          env.GHOSTTY_VT_LIB_DIR = "${libghostty-vt.dev}/lib";
          env.MOLF_BUILD_ID = buildId;
        };

        # The dependencies alone, built once and kept until Cargo.lock moves.
        # A change in our crates rebuilds only our crates.
        cargoArtifacts = craneLib.buildDepsOnly commonArgs;

        # `molf-server` on Linux: static, musl, baseline CPU — the same file
        # that would go to a server (plan/remote.md, D202). libghostty-vt
        # for musl is Ghostty's own expression with Zig's target; the C of
        # `ring` is compiled and the whole linked by the wrappers the dev
        # shell uses (`.cargo/config.toml`), so no nixpkgs cross stdenv is
        # involved.
        muslTarget = "${pkgs.stdenv.hostPlatform.parsed.cpu.name}-unknown-linux-musl";
        libghostty-vt-musl = libghostty-vt.overrideAttrs (old: {
          zigBuildFlags = old.zigBuildFlags ++ [ "-Dtarget=${pkgs.stdenv.hostPlatform.parsed.cpu.name}-linux-musl" ];
        });
        serverArgs = {
          pname = "molf-server";
          inherit version src;
          postUnpack = withPatchedCrates;
          strictDeps = true;
          nativeBuildInputs = [ pkgs.zig_0_16 ];
          CARGO_BUILD_TARGET = muslTarget;
          cargoExtraArgs = "--locked -p molf-server";
          doCheck = false;
          # By store path rather than through `.cargo/config.toml`'s relative
          # ones: the dependencies are built from crane's dummy source, which
          # has no `tools/`. An environment variable wins over `[env]`.
          env = let underscored = builtins.replaceStrings [ "-" ] [ "_" ] muslTarget; in {
            GHOSTTY_VT_LIB_DIR = "${libghostty-vt-musl.dev}/lib";
            MOLF_BUILD_ID = buildId;
            "CC_${underscored}" = "${./tools/zig-cc}";
            "AR_${underscored}" = "${./tools/zig-ar}";
          };
          # `zig cc` wants a cache, and the sandbox's home is not writable.
          preBuild = ''
            export ZIG_GLOBAL_CACHE_DIR="$TMPDIR/zig-cache" ZIG_LOCAL_CACHE_DIR="$TMPDIR/zig-cache"
          '';
        };
        molf-server = craneLib.buildPackage (serverArgs // {
          cargoArtifacts = craneLib.buildDepsOnly serverArgs;
          meta = {
            description = "molf's daemon, static: the sessions without a window";
            mainProgram = "molf-server";
            platforms = lib.platforms.linux;
          };
        });

        # macOS asks for the icon as one `.icns` with every size inside; the
        # `.app` below takes it from the same 1024px source the desktops get.
        # Unlike Linux and Android, macOS draws nothing around an icon: the
        # rounded square must sit in an 824px box on the 1024px canvas, or the
        # icon stands a fifth larger than every other one in the Dock.
        icns = pkgs.runCommand "molf.icns" { nativeBuildInputs = [ pkgs.imagemagick pkgs.libicns ]; } ''
          for size in 16 32 48 128 256 512; do
            magick ${./assets/icon/molf.png} -resize 824x824 -background none \
              -gravity center -extent 1024x1024 -resize "''${size}x''${size}" "icon-''${size}.png"
          done
          png2icns "$out" icon-16.png icon-32.png icon-48.png icon-128.png icon-256.png icon-512.png
        '';

        # What macOS reads before it runs anything (MC1): the identifier is the
        # phone client's, one name for the product on both systems; without it
        # `UNUserNotificationCenter` aborts the process and GPUI turns system
        # notifications off, which is the whole reason the bundle exists. The
        # microphone line is molf's own — until now the question went to the
        # terminal molf was started from.
        infoPlist = pkgs.writeText "Info.plist" ''
          <?xml version="1.0" encoding="UTF-8"?>
          <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
          <plist version="1.0">
          <dict>
            <key>CFBundleDevelopmentRegion</key><string>en</string>
            <key>CFBundleExecutable</key><string>molf</string>
            <key>CFBundleIdentifier</key><string>molf.app</string>
            <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
            <key>CFBundleName</key><string>molf</string>
            <key>CFBundleDisplayName</key><string>molf</string>
            <key>CFBundleIconFile</key><string>molf</string>
            <key>CFBundlePackageType</key><string>APPL</string>
            <key>CFBundleShortVersionString</key><string>${version}</string>
            <key>CFBundleVersion</key><string>${version}</string>
            <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
            <key>LSMinimumSystemVersion</key><string>13.0</string>
            <key>NSHighResolutionCapable</key><true/>
            <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
            <key>NSMicrophoneUsageDescription</key><string>molf records while you hold the dictation key and sends what you said to the speech service named in your settings.</string>
          </dict>
          </plist>
        '';

        # macOS: cargo unifies the features of every package of one
        # invocation (D259), so `-p molf -p molf-server` together would give
        # the window the daemon's HTTP client and TLS (`molf-voice/service`).
        # Two invocations into one build log, which the install reads as
        # crane's own one would be.
        darwinBuild = lib.optionalAttrs isDarwin {
          buildPhaseCargoCommand = ''
            cargoBuildLog=$(mktemp cargoBuildLogXXXX.json)
            cargoWithProfile build --locked --message-format json-render-diagnostics -p molf >"$cargoBuildLog"
            cargoWithProfile build --locked --message-format json-render-diagnostics -p molf-server >>"$cargoBuildLog"
          '';
        };

        molf = craneLib.buildPackage (commonArgs // darwinBuild // {
          inherit cargoArtifacts;
          nativeBuildInputs = commonArgs.nativeBuildInputs
            ++ lib.optionals isLinux [ pkgs.imagemagick ];

          # Linux: the icon is kept once, at 1024px; the sizes a desktop looks
          # for are derived here rather than committed eight times.
          # The server lies beside the window: the window starts it from its
          # own directory (D202).
          # macOS (MC1): the same two binaries, inside an `.app` — `molf`
          # (window and tray) and `molf-server` must sit next to each other
          # (`current_exe`), so both move into `Contents/MacOS` and `bin/`
          # keeps symlinks: `molf` on the command line is the same build, and
          # a launch from the Dock is the one that has a bundle identifier.
          postInstall = if isLinux then ''
            install -Dm755 ${molf-server}/bin/molf-server "$out/bin/molf-server"
            for size in 16 24 32 48 64 128 256 512; do
              dir="$out/share/icons/hicolor/''${size}x''${size}/apps"
              mkdir -p "$dir"
              magick ${./assets/icon/molf.png} -resize "''${size}x''${size}" "$dir/molf.png"
            done
            install -Dm644 ${./assets/molf.desktop} "$out/share/applications/molf.desktop"
          '' else ''
            app="$out/Applications/molf.app"
            mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
            install -Dm644 ${infoPlist} "$app/Contents/Info.plist"
            install -Dm644 ${icns} "$app/Contents/Resources/molf.icns"
            mv "$out/bin/molf" "$out/bin/molf-server" "$app/Contents/MacOS/"
            ln -s "$app/Contents/MacOS/molf" "$out/bin/molf"
            ln -s "$app/Contents/MacOS/molf-server" "$out/bin/molf-server"
          '';

          # After the fixup hooks: the shrink step would otherwise drop the
          # rpath of a library the binary does not link, which is exactly the
          # dlopened ones. Linux only — macOS links the frameworks by name.
          postFixup = lib.optionalString isLinux ''
            patchelf --add-rpath "${lib.makeLibraryPath gpuiLibs}" "$out/bin/molf"
          '';

          meta = {
            description = "Native terminal workspace for coding agents";
            mainProgram = "molf";
            platforms = lib.platforms.linux ++ lib.platforms.darwin;
          };
        });
      in {
        packages = {
          default = molf;
          inherit molf libghostty-vt;
        } // lib.optionalAttrs isLinux {
          inherit molf-server;
        };

        devShells.default = pkgs.mkShell {
          packages = tools ++ lib.optionals isLinux (gpuiLibs ++ audioLibs ++ androidTools ++ [ pkgs.gdb pkgs.rustPlatform.bindgenHook ]);
          env = if isLinux then {
            # The Android build (MB-0). `ANDROID_NDK_HOME` is what cargo-ndk
            # reads; the aapt2 override is the NixOS rule for AGP, whose own
            # aapt2 comes from Maven as a binary that cannot run here.
            JAVA_HOME = pkgs.jdk21.home;
            ANDROID_HOME = androidHome;
            ANDROID_SDK_ROOT = androidHome;
            ANDROID_NDK_HOME = "${androidHome}/ndk-bundle";
            ANDROID_NDK_ROOT = "${androidHome}/ndk-bundle";
            GRADLE_OPTS = "-Dorg.gradle.project.android.aapt2FromMavenOverride=${androidHome}/build-tools/36.0.0/aapt2";
            # No RUST_BACKTRACE here on purpose (A16): it multiplies the cost
            # of every error on a hot path by sixteen.
            # GPUI dlopens vulkan and wayland; pkg-config cannot help with that.
            LD_LIBRARY_PATH = lib.makeLibraryPath (gpuiLibs ++ audioLibs);
            MOLF_ATSPI_LIBEXEC = "${pkgs.at-spi2-core}/libexec";
            # The Windows stand's UEFI firmware: OVMF_CODE.fd, OVMF_VARS.fd.
            MOLF_OVMF = "${pkgs.OVMF.fd}/FV";
          } else { };
          # macOS: nix's clang would link GPUI against nix's copy of the SDK,
          # and Xcode's Metal and frameworks are what GPUI is built with
          # everywhere else; rustup's toolchain and Xcode's `cc` stay in front.
          # The patched crates (D271) on every entry: cargo cannot resolve
          # without them, and a patch that moved since must not build stale.
          shellHook = (if isLinux then ''
            export PATH="$HOME/.cargo/bin:$PATH"
          '' else ''
            export PATH="$HOME/.cargo/bin:/usr/bin:/bin:$PATH"
            unset CC CXX LD NIX_CFLAGS_COMPILE NIX_LDFLAGS SDKROOT DEVELOPER_DIR MACOSX_DEPLOYMENT_TARGET
          '') + ''
            if root="$(git rev-parse --show-toplevel 2>/dev/null)" && [ -x "$root/vendor/patch-crates.sh" ]; then
              "$root/vendor/patch-crates.sh" || echo "vendor/patch-crates.sh failed; cargo will not resolve" >&2
            fi
          '';
        };
      });
}
