//! Do the libraries the five task plugins actually need require WASI?
//! Everything here is pure computation: a YAML/JSON parser, tar+gzip+zip
//! unpacking, sha256, an ANSI SGR parser, semver. Target: wasm32-unknown-unknown,
//! i.e. no WASI, no component model, no host imports at all.
use sha2::Digest;

#[no_mangle]
pub extern "C" fn probe(ptr: *const u8, len: usize) -> u64 {
    let bytes = unsafe { core::slice::from_raw_parts(ptr, len) };
    let mut acc: u64 = 0;

    // JSON (GitHub REST, task 2)
    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) {
        acc += v.as_object().map(|o| o.len()).unwrap_or(0) as u64;
    }
    // YAML (tasks.yaml, task 3)
    if let Ok(v) = serde_yaml_ng::from_slice::<serde_yaml_ng::Value>(bytes) {
        acc += v.as_sequence().map(|s| s.len()).unwrap_or(0) as u64;
    }
    // sha256 of the downloaded archive (task 1)
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    acc += h.finalize()[0] as u64;
    // gzip + tar (task 1)
    let mut dec = flate2::read::GzDecoder::new(bytes);
    let mut ar = tar::Archive::new(&mut dec);
    if let Ok(entries) = ar.entries() {
        acc += entries.count() as u64;
    }
    // zip (task 1, windows-style releases)
    if let Ok(z) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) {
        acc += z.len() as u64;
    }
    // ANSI SGR (task 4, live output colouring)
    struct P(u64);
    impl vte::Perform for P {
        fn csi_dispatch(&mut self, params: &vte::Params, _: &[u8], _: bool, _: char) {
            self.0 += params.len() as u64;
        }
    }
    let mut p = P(0);
    let mut parser = vte::Parser::new();
    parser.advance(&mut p, bytes);
    acc += p.0;
    // semver (release comparison, task 1)
    if let Ok(v) = semver::Version::parse("1.2.3") {
        acc += v.major;
    }
    acc
}
