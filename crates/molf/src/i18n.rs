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
    loader.load_fallback_language(&Catalogues).expect("the English catalogue ships inside the binary");
    loader.set_use_isolating(false);
    loader
});

/// Pick the language the system asks for, once, before the window opens.
pub fn follow_system_language() {
    select("system");
}

/// `appearance.language`: `"system"` or a BCP-47 tag (L2). What is not
/// translated falls back to English phrase by phrase, never to a key.
///
/// Only a choice that changes the languages shown is made. Loading
/// languages rebuilds the bundles with Fluent's bidi isolation on, and it
/// is switched off again only after: anything formatted in between —
/// another thread, another test — gets invisible U+2068/U+2069 around its
/// slots, in the clipboard and in what a test compares. Every window start
/// and every change to `appearance` asks; with the same answer as now,
/// nothing is rebuilt and nobody can see the gap.
pub fn select(language: &str) {
    use fluent_langneg::{NegotiationStrategy, negotiate_languages};
    let requested = match language.parse::<unic_langid::LanguageIdentifier>() {
        Ok(tag) if language != "system" => vec![tag],
        _ => DesktopLanguageRequester::requested_languages(),
    };
    let Ok(available) = LOADER.available_languages(&Catalogues) else { return };
    let chosen: Vec<_> =
        negotiate_languages(&requested, &available, Some(LOADER.fallback_language()), NegotiationStrategy::Filtering)
            .into_iter()
            .cloned()
            .collect();
    if chosen.is_empty() || chosen == LOADER.current_languages() {
        return;
    }
    let _ = LOADER.load_languages(&Catalogues, &chosen);
    LOADER.set_use_isolating(false);
}

/// A message by a key that is not a literal: a command's name comes from the
/// registry, where it is declared next to the command (C10). The catalogue
/// gate checks that every such key exists, since `fl!` cannot.
pub fn label(key: &str) -> String {
    LOADER.get(key)
}

/// The one way to name a string. A typo in the key is a compile error.
#[macro_export]
macro_rules! t {
    ($message_id:literal) => {{ i18n_embed_fl::fl!($crate::i18n::LOADER, $message_id) }};
    ($message_id:literal, $($args:expr),*) => {{
        i18n_embed_fl::fl!($crate::i18n::LOADER, $message_id, $($args),*)
    }};
}

/// The languages there are catalogues for, by tag.
pub fn languages() -> Vec<String> {
    let mut tags: Vec<String> =
        Catalogues::iter().filter_map(|path| path.split('/').next().map(str::to_string)).collect();
    tags.sort();
    tags.dedup();
    tags
}

/// The language shown now, as a tag.
pub fn current() -> String {
    LOADER.current_languages().first().map(|tag| tag.to_string()).unwrap_or_else(|| "en".to_string())
}

/// A language's name in that language — what a person looking for their own
/// recognises, whatever language the interface is in now. Data, not a
/// message: it is never translated.
pub fn autonym(tag: &str) -> String {
    let primary = tag.split(['-', '_']).next().unwrap_or(tag);
    match primary {
        "en" => "English",
        "de" => "Deutsch",
        "es" => "Español",
        "fr" => "Français",
        "it" => "Italiano",
        "ja" => "日本語",
        "pt" => "Português",
        "ru" => "Русский",
        "uk" => "Українська",
        "zh" => "中文",
        _ => tag,
    }
    .to_string()
}
