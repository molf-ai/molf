//! Turns `locales/**/*.ftl` into `src/l10n.rs` — one typed function per message.
//!
//! The generated file is committed like any other source: it is what the rest of
//! the crate calls, and having it in the tree means a reader can see exactly
//! what the catalogue offers without running the build.

fn main() -> std::process::ExitCode {
    // Bidi isolation off: Fluent otherwise wraps every interpolated value in
    // U+2068/U+2069, which is invisible on screen but real in the clipboard,
    // in logs and in tests. Decided once here, unlike the runtime loader where
    // the same flag has to be re-set after every language switch.
    let options = fluent_typed::BuildOptions::default().without_bidi_isolation();
    fluent_typed::build_from_locales_folder(options)
}
