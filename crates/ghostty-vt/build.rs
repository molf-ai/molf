//! Builds libghostty-vt from the Ghostty tree with `zig build` (A9).
//!
//! The tree is not in the repository (D82): `vendor/fetch-ghostty.sh` clones it
//! at the commit pinned in `vendor/ghostty.toml`. Cloning is not done
//! from here on purpose — network access in a build script breaks the build in
//! the Nix sandbox and offline. Zig is a build tool on the same footing as
//! rustc. `GHOSTTY_VT_LIB_DIR` short-circuits the Zig step with a prebuilt
//! library — for packagers and for a CI that caches the 64-second cold build
//! separately.
use std::{path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-env-changed=GHOSTTY_VT_LIB_DIR");
    println!("cargo:rerun-if-env-changed=CARGO_TARGET_DIR");
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent().and_then(|p| p.parent()).expect("crates/ghostty-vt sits under the workspace root");
    let ghostty = root.join("vendor/ghostty");
    // The commit heads every snapshot (`snapshot.rs`): the format holds only
    // within one. Read from the pin, which a prebuilt library is built from
    // as well.
    let pin = root.join("vendor/ghostty.toml");
    println!("cargo:rerun-if-changed={}", pin.display());
    let rev = std::fs::read_to_string(&pin)
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("rev = ").map(|rev| rev.trim().trim_matches('"').to_string()))
        })
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=GHOSTTY_REV={rev}");

    let lib_dir = match std::env::var_os("GHOSTTY_VT_LIB_DIR") {
        Some(dir) => {
            // A prebuilt library replaced in place must relink us. Only this
            // one: the one Zig builds is rewritten during the run and would
            // look newer than the run on every build.
            let dir = PathBuf::from(dir);
            for file in ["libghostty-vt.a", "ghostty-vt-static.lib"] {
                println!("cargo:rerun-if-changed={}", dir.join(file).display());
            }
            dir
        }
        None => {
            // Re-run only when the engine itself changes; the rest of the tree
            // (app, fonts, renderers) cannot affect lib-vt.
            for watched in ["build.zig", "build.zig.zon", "src/terminal", "src/lib_vt.zig", "include/ghostty"] {
                println!("cargo:rerun-if-changed={}", ghostty.join(watched).display());
            }
            assert!(
                ghostty.join("build.zig").exists(),
                "vendor/ghostty is missing; run vendor/fetch-ghostty.sh or set GHOSTTY_VT_LIB_DIR"
            );
            let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("vt");
            // The Zig cache is 410 MB and identical across cargo profiles, so
            // it lives once in the target directory rather than once per
            // OUT_DIR. Cargo does not tell a build script where that
            // directory is; `CARGO_TARGET_DIR` is honoured when exported, and
            // a `target-dir` set only in a cargo config is not seen.
            let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
            let cache = target.join("zig-cache");
            let mut zig = Command::new("zig");
            // `baseline` always: Zig's default is the CPU of the machine that
            // builds, and a daemon built on a new desktop then dies of SIGILL
            // on an older server (research/remote-ssh §3). Ghostty's own nix
            // package passes the same. No xcframework: we link the plain
            // static library, and on macOS Ghostty would otherwise build one
            // whenever `xcodebuild` is on the path — and the stub the Command
            // Line Tools put there fails without a full Xcode.
            zig.current_dir(&ghostty).args([
                "build",
                "-Demit-lib-vt=true",
                "-Doptimize=ReleaseFast",
                "-Dcpu=baseline",
                "-Demit-xcframework=false",
            ]);
            if let Some(target) = zig_target() {
                zig.arg(format!("-Dtarget={target}"));
            }
            let status = zig
                .arg("--prefix")
                .arg(&out)
                .arg("--cache-dir")
                .arg(cache.join("local"))
                .arg("--global-cache-dir")
                .arg(cache.join("global"))
                .status()
                .unwrap_or_else(|e| {
                    panic!("cannot run `zig` ({e}); enter the environment with `nix develop` or set GHOSTTY_VT_LIB_DIR")
                });
            assert!(status.success(), "`zig build` of vendor/ghostty failed");
            out.join("lib")
        }
    };
    // Under MSVC Zig writes `ghostty-vt-static.lib` and, beside it,
    // `ghostty-vt.lib` — the import library of the DLL, which
    // `static=ghostty-vt` would find without a word (spec/windows.md).
    let msvc = std::env::var("TARGET").is_ok_and(|target| target.ends_with("windows-msvc"));
    let (file, name) =
        if msvc { ("ghostty-vt-static.lib", "ghostty-vt-static") } else { ("libghostty-vt.a", "ghostty-vt") };
    assert!(lib_dir.join(file).exists(), "{file} not found in {}", lib_dir.display());
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=static={name}");
}

/// Zig's name for the target cargo builds for, when that is not the machine
/// that builds. A native build passes none: Zig then finds the system's own
/// libc and SDK the way it always did, and a `-Dtarget` naming the host would
/// trade them for Zig's bundled headers for nothing. A cross build must pass
/// it — a library for the host links against musl with `undefined reference
/// to mmap64` (research/remote-ssh §3). Windows always passes it: Zig's own
/// default there is the GNU ABI, and the library must link with MSVC's.
fn zig_target() -> Option<String> {
    let target = std::env::var("TARGET").expect("cargo sets TARGET");
    let host = std::env::var("HOST").expect("cargo sets HOST");
    (target != host || target.ends_with("windows-msvc"))
        .then(|| zig_triple(&target).unwrap_or_else(|| panic!("no Zig target known for `{target}`")))
}

/// `x86_64-unknown-linux-musl` → `x86_64-linux-musl`: the architecture and
/// the system, without the vendor; Apple's systems are `macos` to Zig.
fn zig_triple(rust: &str) -> Option<String> {
    let parts: Vec<&str> = rust.split('-').collect();
    match parts.as_slice() {
        [arch, "apple", "darwin"] => Some(format!("{}-macos", if *arch == "arm64" { "aarch64" } else { arch })),
        [arch, _vendor, "linux", abi] => Some(format!("{arch}-linux-{abi}")),
        [arch, "linux", "android"] => Some(format!("{arch}-linux-android")),
        [arch, "pc", "windows", "msvc"] => Some(format!("{arch}-windows-msvc")),
        _ => None,
    }
}
