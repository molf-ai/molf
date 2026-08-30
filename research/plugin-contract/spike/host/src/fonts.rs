//! Fonts shipped inside the binary.
//!
//! Two families travel with the executable and are registered before the first
//! window opens. This is not a nicety — it is what makes a missing font
//! harmless, and that is the whole point (see decision D2).
//!
//! **Why these two families and not any others.** When a font name cannot be
//! resolved, GPUI walks a hard-wired fallback chain, and that chain starts with
//! two of its own names which expand to exactly "IBM Plex Sans" and "Lilex".
//! Ship those, and an unknown name costs one miss and one hit. Ship anything
//! else, and the chain first probes nine names that are unlikely to exist —
//! which is precisely the trap that cost us a day: a missing family turned a
//! 7 ms frame into a 745 ms one, because every miss rebuilt an error object and
//! captured a backtrace, and text is measured many times per frame.
//!
//! With the families present, a user is free to put any string into the
//! settings file: if it resolves, they get their font; if it does not, they get
//! ours, and nothing else changes. No validation, no probing, no start-up cost.

use gpui::App;

/// Interface font family. Users can override it; this is what they fall back to.
pub const UI_FAMILY: &str = "IBM Plex Sans";

/// Monospace family, used for paths, hashes and terminal output.
pub const MONO_FAMILY: &str = "Lilex";

const UI_REGULAR: &[u8] = include_bytes!("../assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
const UI_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/ibm-plex-sans/IBMPlexSans-SemiBold.ttf");
const MONO_REGULAR: &[u8] = include_bytes!("../assets/fonts/lilex/Lilex-Regular.ttf");

/// Register the embedded fonts. Call once, before any window is opened.
pub fn register(cx: &App) {
    let fonts = vec![
        std::borrow::Cow::Borrowed(UI_REGULAR),
        std::borrow::Cow::Borrowed(UI_SEMIBOLD),
        std::borrow::Cow::Borrowed(MONO_REGULAR),
    ];
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        // Not fatal on its own: the app still runs on whatever the system has.
        // It is worth saying out loud, though, because from here on every text
        // measurement pays for a lookup that will never succeed.
        eprintln!("embedded fonts failed to register: {err}");
    }
}
