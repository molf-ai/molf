//! A plugin that has settings of its own.
//!
//! It reads them both ways on purpose, so the host can measure the difference:
//! `configure` is the host pushing the whole section on change, `describe` is
//! the plugin pulling one key when it needs it.

wit_bindgen::generate!({ world: "plugin", path: "../../wit" });

struct Plugin;

impl Guest for Plugin {
    /// Push. The section arrives as JSON text; the plugin parses it with
    /// whatever it likes — the host has no opinion and no shared type.
    #[cfg(feature = "push")]
    fn configure(section: String) -> String {
        let parsed: serde_json::Value = match serde_json::from_str(&section) {
            Ok(value) => value,
            Err(error) => return format!("bad settings: {error}"),
        };
        let remote = parsed.get("remote").and_then(|value| value.as_str()).unwrap_or("origin");
        let auto = parsed.get("auto_fetch").and_then(|value| value.as_bool()).unwrap_or(false);
        format!("{remote}, auto_fetch={auto}")
    }

    /// Without the push half there is nothing to parse, so the plugin carries
    /// no JSON parser at all.
    #[cfg(not(feature = "push"))]
    fn configure(section: String) -> String {
        format!("{} bytes, unread", section.len())
    }

    /// Pull. Typed, so the plugin needs no parser: this is the whole reason
    /// the contract has one function per kind instead of one returning JSON.
    fn describe() -> String {
        let remote = molf::settings::config::get_string("remote")
            .unwrap_or_else(|| "origin".to_string());
        let auto = molf::settings::config::get_bool("auto_fetch").unwrap_or(false);
        format!("{remote}, auto_fetch={auto}")
    }
}

export!(Plugin);
