//! The build's identifier, as `MOLF_BUILD` (D204, `tools/build-id.rs`).
include!("../../tools/build-id.rs");

fn main() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    println!("cargo:rustc-env=MOLF_BUILD={}", build_id(&workspace));
}
