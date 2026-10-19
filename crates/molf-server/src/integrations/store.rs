//! Where a host keeps its integrations' tokens (D401), and the checks a
//! token and an address pass before either is used.
//!
//! One file per integration, `<state>/integrations/<id>.json`, the file
//! `0600` and its folder `0700`: the state directory, beside the only other
//! secret the daemon has (its network key, `net/`), and not the config
//! directory — that one is the person's, often kept in a dotfiles repository
//! or written by a configuration manager, where a token does not belong.
//! Not `daemon.json` either: its values go to the settings window whole.
//!
//! The token is read here and by the request that uses it, nowhere else.
//! [`Token`] prints as `Token(…)`, and every string that may have come back
//! with it — the service's words, the transport's — passes [`redact`]
//! before it reaches a client or the log.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use molf_proto::IntegrationFailure;
use serde::{Deserialize, Serialize};

/// The longest a service's or a transport's words are kept: a details line,
/// not a page.
const WORDS: usize = 500;

/// The longest token taken. Real ones are tens of characters; this only
/// keeps a mistaken paste of a whole file out of a header.
const TOKEN_MAX: usize = 1024;

/// A token as the daemon holds it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(…)")
    }
}

impl Token {
    /// What the person pasted, without the line break a paste brings along.
    /// Nothing that could end a header line or hide in one: visible ASCII
    /// only. The service's own prefix (`pds_live_`) is not demanded — that
    /// is the service's to judge, and a stand-in's tokens have another.
    pub fn parse(text: &str) -> Result<Token, IntegrationFailure> {
        let text = text.trim();
        let visible = text.bytes().all(|b| b.is_ascii_graphic());
        if text.is_empty() || text.len() > TOKEN_MAX || !visible {
            return Err(IntegrationFailure::BadToken);
        }
        Ok(Token(text.to_string()))
    }

    /// For the `Authorization` header, and for nothing else.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// `text` with this token taken out.
    pub fn redact(&self, text: &str) -> String {
        redact(text, &self.0)
    }
}

/// `text` with every `secret` in it replaced, and cut to a details line.
pub fn redact(text: &str, secret: &str) -> String {
    let clean = if secret.is_empty() { text.to_string() } else { text.replace(secret, "…") };
    match clean.char_indices().nth(WORDS) {
        Some((at, _)) => format!("{}…", &clean[..at]),
        None => clean,
    }
}

/// What is kept of one integration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stored {
    pub token: Token,
    pub base_url: String,
    /// The account the service named, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The service confirmed the token when it was connected.
    #[serde(default)]
    pub verified: bool,
    /// When it was connected, in seconds since the epoch.
    #[serde(default)]
    pub stored_at: u64,
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(state: &Path) -> Store {
        Store { dir: state.join("integrations") }
    }

    pub fn file(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// What is kept of `id`; `None` when nothing is, or what is cannot be
    /// read — said in the log without the file's contents. A file others
    /// may read is made private first.
    pub fn load(&self, id: &str) -> Option<Stored> {
        let path = self.file(id);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(integration = id, "the integration's file is not readable: {error}");
                return None;
            }
        };
        tighten(&path, 0o600);
        tighten(&self.dir, 0o700);
        match serde_json::from_slice::<Stored>(&bytes) {
            Ok(stored) => Some(stored),
            // serde's words may quote the file: not logged.
            Err(_) => {
                tracing::warn!(integration = id, path = %path.display(), "the integration's file is not one of ours");
                None
            }
        }
    }

    /// Written whole, by rename, created private: the token never sits in a
    /// file anyone else may read, not even for a moment.
    pub fn save(&self, id: &str, stored: &Stored) -> io::Result<()> {
        create_private_dir(&self.dir)?;
        let text = serde_json::to_vec_pretty(stored).map_err(io::Error::other)?;
        molf_platform::install::write_if_changed(&self.file(id), &text, 0o600)
    }

    pub fn remove(&self, id: &str) -> io::Result<()> {
        molf_platform::install::remove_if_present(&self.file(id))
    }
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match fs::DirBuilder::new().recursive(true).mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    tighten(dir, 0o700);
    Ok(())
}

/// The profile's own ACL keeps others out on Windows (D207).
#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

/// `path` readable by its owner alone, if it was not.
#[cfg(unix)]
fn tighten(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = fs::metadata(path) else { return };
    if meta.permissions().mode() & 0o077 != 0 {
        tracing::warn!(path = %path.display(), "others could read it: made private");
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
}

#[cfg(not(unix))]
fn tighten(_: &Path, _: u32) {}

/// Where the service is: `given`, else `default`; `https://`, or plain
/// `http://` to this machine — a stand-in's — and nowhere else, so the
/// token never crosses a network in the clear. No user, query or fragment;
/// a path is kept (an instance under one), the last `/` dropped.
pub fn base_url(given: Option<&str>, default: &str) -> Result<String, IntegrationFailure> {
    let text = given.map(str::trim).filter(|text| !text.is_empty()).unwrap_or(default).trim_end_matches('/');
    let bad = IntegrationFailure::BadBaseUrl;
    let (scheme, rest) = text.split_once("://").ok_or(bad.clone())?;
    let scheme = scheme.to_ascii_lowercase();
    if rest.is_empty() || rest.contains(['?', '#', '@', '\\']) || !rest.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad);
    }
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']').ok_or(bad.clone())?;
            (host, after.strip_prefix(':'))
        }
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    if host.is_empty() || port.is_some_and(|port| port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit())) {
        return Err(bad);
    }
    let here = matches!(host.to_ascii_lowercase().as_str(), "127.0.0.1" | "localhost" | "::1");
    match scheme.as_str() {
        "https" => Ok(format!("https://{rest}")),
        "http" if here => Ok(format!("http://{rest}")),
        _ => Err(bad),
    }
}
