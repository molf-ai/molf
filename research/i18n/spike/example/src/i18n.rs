//! The localisation layer: one loader, one macro, and one place the catalogues
//! come from — inside the binary, and nowhere else.
//!
//! A translation reaches users as a pull request, not as a file dropped next to
//! the executable (D12). What that buys is worth naming, because it is easy to
//! miss: every string that ships has been read by someone with commit rights.
//! A catalogue is not passive data — it is what the application says to a
//! person, and a file dropped into a folder could rewrite "Delete repository?"
//! into anything at all.

use std::sync::Mutex;

use i18n_embed::{
    DesktopLanguageRequester, LanguageLoader,
    fluent::{FluentLanguageLoader, fluent_language_loader},
};
use once_cell::sync::Lazy;
use rust_embed::RustEmbed;
use unic_langid::LanguageIdentifier;

/// Every catalogue, inside the binary. English is always present and always
/// complete: it is the fallback, and it is why a missing translation degrades
/// to English rather than to a key.
#[derive(RustEmbed)]
#[folder = "i18n"]
struct Catalogues;

pub static LOADER: Lazy<FluentLanguageLoader> = Lazy::new(|| {
    let loader = fluent_language_loader!();
    loader
        .load_fallback_language(&Catalogues)
        .expect("the English catalogue ships inside the binary");
    disable_bidi_isolation(&loader);
    loader
});

/// Serialises language switches.
///
/// `select` rebuilds the bundles and turns bidi isolation back on, so there is
/// a window between it and the flag being cleared again. A thread switching
/// while another renders would print isolates out of that window — found by two
/// tests running in parallel. In the application switching happens on the main
/// thread between frames, but the lock costs nothing and removes the class.
pub static SWITCHING: Mutex<()> = Mutex::new(());

/// Held by a reader for as long as it needs the language it selected. Only the
/// tests need it: the application has one thread that both switches and draws.
pub static READING: Mutex<()> = Mutex::new(());

/// Pick the language the system asks for. Called once at startup, before the
/// window opens — a label that changes language after it is drawn is worse than
/// one that never changes.
pub fn follow_system_language() {
    let _guard = SWITCHING.lock().expect("language lock");
    let requested = DesktopLanguageRequester::requested_languages();
    let _ = i18n_embed::select(&*LOADER, &Catalogues, &requested);
    disable_bidi_isolation(&LOADER);
}

/// Switch language while the application is running.
///
/// Returns the languages actually loaded — a request for `de` on a build
/// without German answers with English, and the caller can say so.
pub fn set_language(tag: &str) -> Vec<LanguageIdentifier> {
    let _guard = SWITCHING.lock().expect("language lock");
    let Ok(requested) = tag.parse::<LanguageIdentifier>() else {
        return Vec::new();
    };
    let loaded = i18n_embed::select(&*LOADER, &Catalogues, &[requested]).unwrap_or_default();
    disable_bidi_isolation(&LOADER);
    loaded
}

/// Which languages this build carries. What a settings screen offers.
pub fn available_languages() -> Vec<String> {
    let mut languages: Vec<String> = Catalogues::iter()
        .filter_map(|path| path.split('/').next().map(str::to_string))
        .collect();
    languages.sort();
    languages.dedup();
    languages
}

/// Fluent wraps every substituted value in directional isolates
/// (U+2068 … U+2069) so Arabic inside an English sentence lays out correctly.
/// In a terminal workspace they are invisible on screen but real in the
/// clipboard, in logs and in test assertions — so they are off.
///
/// This has to run again after every `select`: selecting a language rebuilds
/// the bundles, and a rebuilt bundle comes back with isolation switched on.
/// Setting it once at construction looks right and silently stops working.
fn disable_bidi_isolation(loader: &FluentLanguageLoader) {
    loader.set_use_isolating(false);
}

/// The one way to name a string. A typo in the key is a compile error.
#[macro_export]
macro_rules! t {
    ($message_id:literal) => {{ i18n_embed_fl::fl!($crate::i18n::LOADER, $message_id) }};
    ($message_id:literal, $($args:expr),*) => {{
        i18n_embed_fl::fl!($crate::i18n::LOADER, $message_id, $($args),*)
    }};
}
