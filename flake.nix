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

  outputs = { nixpkgs, flake-utils, crane, rust-overlay, ghostty, ... }:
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
        ];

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
        # default settings, Claude Code's plugin). Tests, docs and research stay out, so editing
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
            ./crates/molf-agents/src/claude_plugin
            ./crates/molf-daemon/shell
            ./crates/molf-keymap/keymaps
            ./crates/molf-settings/src/defaults
          ];
        };

        version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;

        commonArgs = {
          pname = "molf";
          inherit version src;
          strictDeps = true;
          nativeBuildInputs = [ pkgs.pkg-config pkgs.rustPlatform.bindgenHook ];
          buildInputs = lib.optionals isLinux gpuiLibs ++ audioLibs;
          # The window and the hook; `live` and `xtask` are development tools.
          cargoExtraArgs = "--locked -p molf -p molf-hook";
          # The tests need a display and a bus (TS3); the plan's test command
          # runs them, not the package.
          doCheck = false;
          # build.rs links the prebuilt library instead of running Zig.
          env.GHOSTTY_VT_LIB_DIR = "${libghostty-vt.dev}/lib";
        };

        # The dependencies alone, built once and kept until Cargo.lock moves.
        # A change in our crates rebuilds only our crates.
        cargoArtifacts = craneLib.buildDepsOnly commonArgs;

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

        molf = craneLib.buildPackage (commonArgs // {
          inherit cargoArtifacts;
          nativeBuildInputs = commonArgs.nativeBuildInputs
            ++ lib.optionals isLinux [ pkgs.imagemagick ];

          # Linux: the icon is kept once, at 1024px; the sizes a desktop looks
          # for are derived here rather than committed eight times.
          # macOS (MC1): the same two binaries, inside an `.app` — the window,
          # the daemon and the tray are one executable, and `molf-hook` must
          # sit next to it (`current_exe`), so both move into `Contents/MacOS`
          # and `bin/` keeps symlinks: `molf` on the command line is the same
          # build, and a launch from the Dock is the one that has a bundle
          # identifier.
          postInstall = if isLinux then ''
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
            mv "$out/bin/molf" "$out/bin/molf-hook" "$app/Contents/MacOS/"
            ln -s "$app/Contents/MacOS/molf" "$out/bin/molf"
            ln -s "$app/Contents/MacOS/molf-hook" "$out/bin/molf-hook"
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
          } else { };
          # macOS: nix's clang would link GPUI against nix's copy of the SDK,
          # and Xcode's Metal and frameworks are what GPUI is built with
          # everywhere else; rustup's toolchain and Xcode's `cc` stay in front.
          shellHook = if isLinux then ''
            export PATH="$HOME/.cargo/bin:$PATH"
          '' else ''
            export PATH="$HOME/.cargo/bin:/usr/bin:/bin:$PATH"
            unset CC CXX LD NIX_CFLAGS_COMPILE NIX_LDFLAGS SDKROOT DEVELOPER_DIR MACOSX_DEPLOYMENT_TARGET
          '';
        };
      });
}
