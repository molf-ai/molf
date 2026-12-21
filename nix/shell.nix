# `nix develop`: `cargo build` with Rust by the pin in rust-toolchain.toml —
# from nix on Linux, from rustup on macOS — and Zig building libghostty-vt
# from vendor/ghostty;
# here come the GPUI system libraries, the virtual display and the
# accessibility bus the live tests run under, and the phone's SDK.
{ pkgs, rustToolchain, gpuiLibs, audioLibs }:
let
  inherit (pkgs) lib;
  isLinux = pkgs.stdenv.hostPlatform.isLinux;

  # What both systems build with; the rest of the shell is Linux's: GPUI's
  # libraries, the live layer's display and bus, the phone's SDK. On macOS
  # the compiler and the SDK are Xcode's own, and the tray, the window and the
  # daemon are checked by hand.
  tools = with pkgs; [
    pkg-config cmake jq git
    zig_0_17                       # libghostty-vt is built by build.rs
    hyperfine
  ] ++ lib.optionals isLinux [
    rust
    gcc vulkan-headers
    at-spi2-core dbus xvfb         # live tests: bus, registry, display
    xdotool xmodmap imagemagick xclip      # synthetic input, screenshots, the clipboard
    openssh                        # live `remote`: an sshd of the test's own
    qemu_kvm xorriso               # the Windows stand (`cargo xtask windows-image`)
    cargo-xwin xwinTools           # `cargo xwin check --target x86_64-pc-windows-msvc`
  ];

  # The package's toolchain, and the target cargo-xwin checks for: it is no
  # target of the package, so the pin does not name it.
  rust = (rustToolchain pkgs).override (pin: { targets = pin.targets ++ [ "x86_64-pc-windows-msvc" ]; });

  # What cargo-xwin calls for the C in the dependencies and for resources,
  # and nothing else of LLVM: a whole unwrapped clang on the path would
  # shadow the dev shell's `cc` and `cpp`, which know where nix keeps the
  # headers.
  xwinTools = pkgs.runCommand "xwin-tools" { } ''
    mkdir -p $out/bin
    ln -s ${pkgs.llvmPackages.clang-unwrapped}/bin/clang-cl $out/bin/clang-cl
    ln -s ${pkgs.llvmPackages.lld}/bin/lld-link $out/bin/lld-link
    ln -s ${pkgs.llvmPackages.llvm}/bin/llvm-lib $out/bin/llvm-lib
    ln -s ${pkgs.llvmPackages.llvm}/bin/llvm-rc $out/bin/llvm-rc
  '';

  # The phone: one SDK composition with the NDK
  # `cargo-ndk` links against, the platform the app targets, and a headless
  # emulator with a system image of the same platform for the live layer.
  # Everything Google ships as a binary is patched by androidenv to run on
  # NixOS, which the plain downloads do not.
  android = pkgs.androidenv.composeAndroidPackages {
    platformVersions = [ "37.0" "37.2" ];
    buildToolsVersions = [ "37.0.0" ];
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
    gradle_9                       # AGP wants a Gradle the wrapper would download; nixpkgs' serves instead
    cargo-ndk                      # the .so for arm64-v8a and x86_64
  ];
in
pkgs.mkShell {
  packages = tools ++ lib.optionals isLinux (gpuiLibs ++ audioLibs ++ androidTools ++ [ pkgs.gdb pkgs.rustPlatform.bindgenHook ]);
  env = if isLinux then {
    # The Android build. `ANDROID_NDK_HOME` is what cargo-ndk reads;
    # the aapt2 override is the NixOS rule for AGP, whose own aapt2 comes
    # from Maven as a binary that cannot run here.
    JAVA_HOME = pkgs.jdk21.home;
    ANDROID_HOME = androidHome;
    ANDROID_SDK_ROOT = androidHome;
    ANDROID_NDK_HOME = "${androidHome}/ndk-bundle";
    ANDROID_NDK_ROOT = "${androidHome}/ndk-bundle";
    GRADLE_OPTS = "-Dorg.gradle.project.android.aapt2FromMavenOverride=${androidHome}/build-tools/37.0.0/aapt2";
    # No RUST_BACKTRACE here on purpose: it multiplies the cost of
    # every error on a hot path by sixteen.
    # GPUI dlopens vulkan and wayland; pkg-config cannot help with that.
    LD_LIBRARY_PATH = lib.makeLibraryPath (gpuiLibs ++ audioLibs);
    MOLF_ATSPI_LIBEXEC = "${pkgs.at-spi2-core}/libexec";
    # The Windows stand's UEFI firmware: OVMF_CODE.fd, OVMF_VARS.fd.
    MOLF_OVMF = "${pkgs.OVMF.fd}/FV";
  } else { };
  # macOS: nix's clang would link GPUI against nix's copy of the SDK, and
  # Xcode's Metal and frameworks are what GPUI is built with everywhere else;
  # rustup's toolchain and Xcode's `cc` stay in front. The patched crates
  # on every entry: cargo cannot resolve without them, and a patch
  # that moved since must not build stale.
  shellHook = lib.optionalString (!isLinux) ''
    export PATH="$HOME/.cargo/bin:/usr/bin:/bin:$PATH"
    unset CC CXX LD NIX_CFLAGS_COMPILE NIX_LDFLAGS SDKROOT DEVELOPER_DIR MACOSX_DEPLOYMENT_TARGET
  '' + ''
    if root="$(git rev-parse --show-toplevel 2>/dev/null)" && [ -x "$root/vendor/patch-crates.sh" ]; then
      "$root/vendor/patch-crates.sh" || echo "vendor/patch-crates.sh failed; cargo will not resolve" >&2
    fi
  '';
}
