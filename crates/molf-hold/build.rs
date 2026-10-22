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
    std::fs::write(&script, RESOURCE).expect("OUT_DIR is writable");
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

const RESOURCE: &str = r#"1 VERSIONINFO
FILEVERSION 0,1,0,0
PRODUCTVERSION 0,1,0,0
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
      VALUE "FileVersion", "0.1.0\0"
      VALUE "ProductName", "molf\0"
      VALUE "ProductVersion", "0.1.0\0"
      VALUE "OriginalFilename", "molf-hold.exe\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#;
