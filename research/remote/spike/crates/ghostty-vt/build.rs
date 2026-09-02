//! Links the prebuilt libghostty-vt.
//!
//! The library is built out of tree by `spike/build_vt.sh` (Zig), never from
//! `cargo build`: putting Zig into every build was one of the costs the engine
//! research measured, and this spike should not pay it silently. The lookup
//! order is an explicit override, then this spike's own `vt-out`, then the one
//! `research/terminal-engine` already built from the same Ghostty commit.
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=GHOSTTY_VT_LIB_DIR");
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let spike = manifest.parent().and_then(|p| p.parent()).expect("crates/ghostty-vt sits under spike/");
    let candidates = [
        std::env::var("GHOSTTY_VT_LIB_DIR").ok().map(PathBuf::from),
        Some(spike.join("vt-out/lib")),
        Some(spike.join("../../terminal-engine/spike/vt-out/lib")),
    ];
    let dir = candidates
        .into_iter()
        .flatten()
        .find(|dir| dir.join("libghostty-vt.a").exists())
        .unwrap_or_else(|| {
            panic!(
                "libghostty-vt.a not found; run spike/build_vt.sh (needs zig) or set GHOSTTY_VT_LIB_DIR"
            )
        });
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=ghostty-vt");
}
