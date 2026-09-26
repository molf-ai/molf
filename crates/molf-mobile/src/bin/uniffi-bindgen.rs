//! `uniffi-bindgen` for this workspace: the generator runs against the built
//! library (`generate --library`), so the Kotlin it writes is exactly the
//! interface the `.so` exports and nothing is declared twice.

fn main() {
    uniffi::uniffi_bindgen_main()
}
