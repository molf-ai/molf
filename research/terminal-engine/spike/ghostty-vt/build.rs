// libghostty-vt is built out of tree (see spike/build_vt.sh) because building
// it here would put Zig into the loop of every `cargo build` — which is one of
// the things this spike is measuring, not something it should pay silently.
fn main() {
    println!("cargo:rerun-if-env-changed=GHOSTTY_VT_LIB_DIR");
    if let Ok(dir) = std::env::var("GHOSTTY_VT_LIB_DIR") {
        println!("cargo:rustc-link-search=native={dir}");
        println!("cargo:rustc-link-lib=static=ghostty-vt");
        println!("cargo:rustc-cfg=ghostty");
    }
    println!("cargo:rustc-check-cfg=cfg(ghostty)");
}
