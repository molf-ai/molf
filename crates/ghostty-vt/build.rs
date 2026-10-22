//! Builds libghostty-vt from the Ghostty tree with `zig build` (A9).
//!
//! The tree is not in the repository (D82): `vendor/fetch-ghostty.sh` clones it
//! at the pinned commit, and the pin lives in that script. Cloning is not done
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

    let lib_dir = match std::env::var_os("GHOSTTY_VT_LIB_DIR") {
        Some(dir) => {
            // A prebuilt library replaced in place must relink us. Only this
            // one: the one Zig builds is rewritten during the run and would
            // look newer than the run on every build.
            let dir = PathBuf::from(dir);
            println!("cargo:rerun-if-changed={}", dir.join("libghostty-vt.a").display());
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
            let status = Command::new("zig")
                .current_dir(&ghostty)
                .args(["build", "-Demit-lib-vt=true", "-Doptimize=ReleaseFast", "--prefix"])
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
    let archive = lib_dir.join("libghostty-vt.a");
    assert!(archive.exists(), "libghostty-vt.a not found in {}", lib_dir.display());
    // The archive alone: beside a libghostty-vt.dylib, Apple's linker takes the dylib for `-l`.
    let alone = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("archive");
    std::fs::create_dir_all(&alone).expect("a directory for the archive");
    std::fs::copy(&archive, alone.join("libghostty-vt.a")).expect("the archive copied");
    println!("cargo:rustc-link-search=native={}", alone.display());
    println!("cargo:rustc-link-lib=static=ghostty-vt");
}
