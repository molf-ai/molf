//! The server's own catalogue (D11): what it says on the command line. The
//! same arrangement as the window's, smaller — no language switch at run
//! time, the system's language once.

use i18n_embed::{
    DesktopLanguageRequester,
    fluent::{FluentLanguageLoader, fluent_language_loader},
};
use once_cell::sync::Lazy;
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "i18n"]
struct Catalogues;

pub static LOADER: Lazy<FluentLanguageLoader> = Lazy::new(|| {
    let loader = fluent_language_loader!();
    let _ = i18n_embed::select(&loader, &Catalogues, &DesktopLanguageRequester::requested_languages());
    // Without this, substitutions grow invisible U+2068/U+2069 that end up
    // in a terminal and in tests.
    loader.set_use_isolating(false);
    loader
});

/// The one way to name a string. A typo in the key is a compile error.
#[macro_export]
macro_rules! t {
    ($message_id:literal) => {{ i18n_embed_fl::fl!($crate::i18n::LOADER, $message_id) }};
    ($message_id:literal, $($args:expr),*) => {{
        i18n_embed_fl::fl!($crate::i18n::LOADER, $message_id, $($args),*)
    }};
}
