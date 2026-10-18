//! The protocol's fingerprint, as `MOLF_WIRE` (D286): a hash of this
//! crate's sources, so two builds that read the stream the same way say so
//! without anyone bumping a number. A daemon is reached and spoken to when
//! its fingerprint is ours, whatever else changed between the builds.
//!
//! Comments and blank lines do not count: rewording a doc comment is not a
//! new protocol. Anything else in `src/` does, even a helper that changes
//! nothing on the wire — a false alarm costs one question about restarting,
//! a missed change costs a stream neither side can read.

use std::path::{Path, PathBuf};

fn main() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    println!("cargo:rerun-if-changed={}", src.display());
    let mut files = Vec::new();
    collect(&src, &mut files);
    files.sort();
    // FNV-1a: stable across Rust releases, unlike `DefaultHasher`, so the
    // window, the daemon and the phone built by different compilers agree.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            hash = (hash ^ *b as u64).wrapping_mul(0x100_0000_01b3);
        }
    };
    for file in &files {
        let name = file.strip_prefix(&src).expect("under src").to_string_lossy().replace('\\', "/");
        feed(name.as_bytes());
        feed(b"\n");
        let text = std::fs::read_to_string(file).expect("a source file is text");
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with("//")) {
            feed(line.as_bytes());
            feed(b"\n");
        }
    }
    println!("cargo:rustc-env=MOLF_WIRE={hash:016x}");
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("src is readable").map(|entry| entry.expect("src is readable")) {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}
