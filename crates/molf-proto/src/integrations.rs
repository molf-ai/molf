//! Integrations (D400): services a host is connected to — paste.dev.su the
//! first, OpenRouter the second (D459) — that the person and the agents of
//! that host both use.
//!
//! The credential is the host's: it travels once, from a window of that
//! host's machine (or from `molf-server ctl` on it) to its daemon, which
//! keeps it on disk where only the daemon reads it (D401) and makes every
//! request to the service itself. What comes back to a client is never the
//! token: whether it is connected, the account the service named, the base
//! address, and what went wrong last. A phone may publish and list; it
//! connects nothing (MB5).

use serde::{Deserialize, Serialize};

use crate::session::SessionId;

/// The id of paste.dev.su among the integrations: the word on the wire, the
/// name of its file on the host, and what `ctl integrations` takes.
pub const PASTEDEV: &str = "pastedev";

/// The id of OpenRouter (D459): its key starts Claude Code on another
/// vendor's models (`Call::SpawnOpenRouter`), and is the host's as
/// paste.dev.su's token is.
pub const OPENROUTER: &str = "openrouter";

/// A model's id as OpenRouter names it — `deepseek/deepseek-v3.2`,
/// `~deepseek/deepseek-pro-latest` for the vendor's latest — checked on
/// both ends (D459): what the window offers and what the daemon types. A
/// word every shell takes once quoted, and nothing that could end a line or
/// start another: letters, digits and `._:/~-`, at most 128 of them.
pub fn openrouter_model_ok(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'~' | b'-'))
}

/// One of the person's words for Claude Code on OpenRouter (D459) —
/// `--dangerously-skip-permissions`, `--permission-mode=plan` — checked on
/// both ends, as a model's id is: the window says which word of its line
/// will not do, the daemon refuses what a window did not check. A plain
/// word: no space, quote, `~` or anything else a shell reads — the line is
/// quoted anyway, but `~/notes` quoted is no folder, and what is refused
/// here is what `agent.command` was never meant to carry. Never `--model`:
/// the model is the call's own, and a second one in the flags would be
/// what a run resumed after a restart keeps.
pub fn openrouter_flag_ok(word: &str) -> bool {
    (1..=128).contains(&word.len())
        && !word.starts_with(['=', '~', '#'])
        && word != "--model"
        && !word.starts_with("--model=")
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'=' | b':' | b'/' | b','))
}

/// A credential on its way to the daemon. Serialized as the plain string it
/// is — the daemon needs it whole — and never printed: `{:?}` of a call
/// that carries one shows `Secret(…)`, so a log line of the call cannot
/// leak it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Secret(text.into())
    }

    /// The text itself, for the one place that sends it on.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// One integration as a client is told it. Every integration the daemon
/// knows is listed, connected or not, so a settings page shows the ones it
/// could connect too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationInfo {
    /// [`PASTEDEV`] or [`OPENROUTER`].
    pub id: String,
    pub connected: bool,
    /// Who the service says the token belongs to, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Where the service is, as connected: `https://paste.dev.su`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Connected without the service having confirmed the token: it has no
    /// way to ask. A publish is the first word on it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unverified: bool,
    /// What went wrong the last time the token was used — a token the
    /// service no longer takes — until it works again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<IntegrationFailure>,
}

/// What a paste is to the service, as `pastedev-cli --type` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasteKind {
    Code,
    Markdown,
    Html,
}

impl PasteKind {
    pub const ALL: [PasteKind; 3] = [PasteKind::Code, PasteKind::Markdown, PasteKind::Html];

    /// The service's word for it, which is also the protocol's.
    pub fn name(self) -> &'static str {
        match self {
            PasteKind::Code => "code",
            PasteKind::Markdown => "markdown",
            PasteKind::Html => "html",
        }
    }

    pub fn from_name(name: &str) -> Option<PasteKind> {
        PasteKind::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// What a file of this name is, the way `pastedev-cli publish` infers
    /// it: `.md` and `.markdown` are Markdown, `.html` and `.htm` HTML,
    /// anything else code.
    pub fn for_file(name: &str) -> PasteKind {
        let extension = name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
        match extension.as_str() {
            "md" | "markdown" => PasteKind::Markdown,
            "html" | "htm" => PasteKind::Html,
            _ => PasteKind::Code,
        }
    }
}

/// What is published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum PasteSource {
    /// Text the client has: a selection, a message, the clipboard.
    Text { content: String },
    /// The changes of the repository a session's folder is in, read by the
    /// daemon on its host — one file's, or all of them — so that a diff of
    /// a megabyte does not travel to the window and back first.
    Diff {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
}

/// Why an integration call did nothing. Codes and data; the words are the
/// client's. Every string in here is the service's or the transport's, with
/// the token taken out by the daemon before it left (D401).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum IntegrationFailure {
    /// No integration of that id here.
    UnknownIntegration,
    /// A publish with nothing connected.
    NotConnected,
    /// The token is empty, or holds what no token holds: spaces, line
    /// breaks, control characters.
    BadToken,
    /// Not `https://…` — plain `http://` only to this machine — or not an
    /// address at all.
    BadBaseUrl,
    /// Nothing to publish.
    Empty,
    /// More than the service takes, in bytes; nothing was sent.
    TooLarge { limit: u64 },
    /// The service answered with a refusal: its status, and its code and
    /// message when it sent its envelope.
    Refused {
        status: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// The request did not get through.
    Unreachable { detail: String },
    /// An answer came that is not the service's shape, or a file or a diff
    /// could not be read.
    Unreadable { detail: String },
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_never_printed() {
        let secret = Secret::new("pds_test_x");
        assert_eq!(format!("{secret:?}"), "Secret(…)");
        assert_eq!(serde_json::to_string(&secret).unwrap(), "\"pds_test_x\"");
    }

    #[test]
    fn the_kind_of_a_file_is_its_extension_as_the_cli_reads_it() {
        assert_eq!(PasteKind::for_file("report.md"), PasteKind::Markdown);
        assert_eq!(PasteKind::for_file("NOTES.Markdown"), PasteKind::Markdown);
        assert_eq!(PasteKind::for_file("index.htm"), PasteKind::Html);
        assert_eq!(PasteKind::for_file("main.rs"), PasteKind::Code);
        assert_eq!(PasteKind::for_file("Makefile"), PasteKind::Code);
        for kind in PasteKind::ALL {
            assert_eq!(PasteKind::from_name(kind.name()), Some(kind));
        }
        assert_eq!(PasteKind::from_name("text"), None);
    }
}
