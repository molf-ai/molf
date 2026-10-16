//! The build's identifier, as `MOLF_BUILD` (D204, `tools/build-id.rs`), and
//! on Windows the program's icon.
include!("../../tools/build-id.rs");

fn main() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    println!("cargo:rustc-env=MOLF_BUILD={}", build_id(&workspace));
    windows_icon();
}

/// Resource 1 of `molf.exe` is its icon: GPUI gives it to every window and
/// the taskbar (`load_icon` in gpui-pre-windows), Explorer shows it on the
/// file. Compiled where the program is built for Windows, which is Windows
/// (the window needs `fxc.exe`); a check from another system (`cargo xwin
/// check`) may have no resource compiler, and loses nothing by it.
fn windows_icon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Not `canonicalize`: rc.exe does not take its `\\?\` form.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("crates/molf in a workspace");
    let icon = root.join("assets").join("windows").join("molf.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let script = out.join("molf.rc");
    let quoted = icon.display().to_string().replace('\\', "\\\\");
    std::fs::write(&script, format!("1 ICON \"{quoted}\"\n")).expect("OUT_DIR is writable");
    let compiled = embed_resource::compile(&script, embed_resource::NONE);
    if cfg!(windows) {
        if let Err(error) = compiled.manifest_required() {
            panic!("the icon resource was not compiled: {error}");
        }
    } else if let Err(error) = compiled.manifest_optional() {
        println!("cargo:warning=the icon resource was not compiled: {error}");
    }
}
