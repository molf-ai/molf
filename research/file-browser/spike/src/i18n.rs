//! The localisation layer, as decided in D11 and D12: catalogues inside the
//! binary, keys checked at compile time, nothing loaded from disk.

use i18n_embed::{
    DesktopLanguageRequester, LanguageLoader,
    fluent::{FluentLanguageLoader, fluent_language_loader},
};
use once_cell::sync::Lazy;
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "i18n"]
struct Catalogues;

pub static LOADER: Lazy<FluentLanguageLoader> = Lazy::new(|| {
    let loader = fluent_language_loader!();
    loader
        .load_fallback_language(&Catalogues)
        .expect("the English catalogue ships inside the binary");
    loader.set_use_isolating(false);
    loader
});

/// Pick the language the system asks for, once, before the window opens.
pub fn follow_system_language() {
    let requested = DesktopLanguageRequester::requested_languages();
    let _ = i18n_embed::select(&*LOADER, &Catalogues, &requested);
    // Selecting rebuilds the bundles and turns bidi isolation back on: it has
    // to be switched off again after every `select` (research/i18n).
    LOADER.set_use_isolating(false);
}

/// The one way to name a string. A typo in the key is a compile error.
#[macro_export]
macro_rules! t {
    ($message_id:literal) => {{ i18n_embed_fl::fl!($crate::i18n::LOADER, $message_id) }};
    ($message_id:literal, $($args:expr),*) => {{
        i18n_embed_fl::fl!($crate::i18n::LOADER, $message_id, $($args),*)
    }};
}
