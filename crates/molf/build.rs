//! The build's identifier, as `MOLF_BUILD` (`tools/build-id.rs`), and
//! on Windows the program's icon and manifest.
include!("../../tools/build-id.rs");

fn main() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    println!("cargo:rustc-env=MOLF_BUILD={}", build_id(&workspace));
    windows_resources();
}

/// Resource 1 of `molf.exe` is its icon: GPUI gives it to every window and
/// the taskbar (`load_icon` in gpui-fast-windows), Explorer shows it on the
/// file. Beside it the manifest: per-monitor DPI and Common Controls 6, which
/// GPUI Fast leaves to the program when GPUI Kit selects it
/// (`windows-manifest-provided-by-host`); the file is GPUI's own. Compiled
/// where the program is built for Windows, which is Windows (the window
/// needs `fxc.exe`); a check from another system (`cargo xwin check`) may
/// have no resource compiler, and loses nothing by it.
fn windows_resources() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Not `canonicalize`: rc.exe does not take its `\\?\` form.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("crates/molf in a workspace");
    let windows = root.join("assets").join("windows");
    let icon = windows.join("molf.ico");
    let manifest = windows.join("molf.manifest.xml");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed={}", manifest.display());
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let script = out.join("molf.rc");
    let quoted = |path: &std::path::Path| path.display().to_string().replace('\\', "\\\\");
    // 24 is RT_MANIFEST.
    let rc = format!("1 ICON \"{}\"\n1 24 \"{}\"\n", quoted(&icon), quoted(&manifest));
    std::fs::write(&script, rc).expect("OUT_DIR is writable");
    let compiled = embed_resource::compile(&script, embed_resource::NONE);
    if cfg!(windows) {
        if let Err(error) = compiled.manifest_required() {
            panic!("the icon and manifest resource was not compiled: {error}");
        }
    } else if let Err(error) = compiled.manifest_optional() {
        println!("cargo:warning=the icon and manifest resource was not compiled: {error}");
    }
}
