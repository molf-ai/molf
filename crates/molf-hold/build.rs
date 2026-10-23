//! On Windows the holder's version resource: Task Manager and Process
//! Explorer show a process by its file's description, and a list of
//! `molf-hold.exe` says nothing to the person who opens it — «molf session»
//! does (spec/windows.md WIN9a). A resource, not a catalogue's message: the
//! system reads it from the file, in the one language it was built in.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let script = out.join("molf-hold.rc");
    std::fs::write(&script, resource(env!("CARGO_PKG_VERSION"))).expect("OUT_DIR is writable");
    let compiled = embed_resource::compile(&script, embed_resource::NONE);
    // As `crates/molf/build.rs`: a check from another system may have no
    // resource compiler, and loses only the description.
    if cfg!(windows) {
        if let Err(error) = compiled.manifest_required() {
            panic!("the version resource was not compiled: {error}");
        }
    } else if let Err(error) = compiled.manifest_optional() {
        println!("cargo:warning=the version resource was not compiled: {error}");
    }
}

/// The resource for `version`, the workspace's: the number in Explorer's
/// details is the build's, not one written here once and forgotten.
fn resource(version: &str) -> String {
    // FILEVERSION is four numbers; a pre-release suffix has no place there
    // and stays in the text.
    let mut numbers: Vec<u16> = version.split(['.', '-', '+']).take(3).map(|part| part.parse().unwrap_or(0)).collect();
    numbers.resize(4, 0);
    let numbers = numbers.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    format!(
        r#"1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEFLAGSMASK 0x3f
FILEFLAGS 0x0
FILEOS 0x40004
FILETYPE 0x1
FILESUBTYPE 0x0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileDescription", "molf session\0"
      VALUE "FileVersion", "{version}\0"
      VALUE "ProductName", "molf\0"
      VALUE "ProductVersion", "{version}\0"
      VALUE "OriginalFilename", "molf-hold.exe\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    )
}
