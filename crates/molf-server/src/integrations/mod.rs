//! The services this host is connected to (D400): their tokens on disk
//! (`store`, D401), the requests made with them (`pastedev`, D402; the key's
//! check of `openrouter`, D459), and what clients are told — never the
//! token.
//!
//! The hub's side — connecting, publishing, telling every subscriber — is
//! `hub/integrations.rs`; the calls on a connection are
//! `server/integrations.rs`; the agents' way in is `molf-server mcp`, and
//! OpenRouter's key goes into a session's environment (`hub/openrouter.rs`).

pub mod openrouter;
pub mod pastedev;
pub mod store;
#[cfg(test)]
mod tests;

use std::{collections::BTreeMap, sync::Mutex, time::Duration};

use molf_platform::Dirs;
use molf_proto::{IntegrationFailure, IntegrationInfo, OPENROUTER, PASTEDEV};

use self::store::{Store, Stored, Token};

/// Every integration this build knows, in the order a page lists them.
pub const KNOWN: &[&str] = &[PASTEDEV, OPENROUTER];

/// Whom a token is for: a moment's question, to either service.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(15);

/// What a service said of a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub account: Option<String>,
    /// `false`: an instance without the endpoint to ask — kept, and the
    /// first use is the first word on it.
    pub verified: bool,
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        // A refusal is an answer with a status and the service's envelope,
        // not an error to lose them in.
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}

fn user_agent() -> String {
    format!("flof/{}", env!("CARGO_PKG_VERSION"))
}

/// Where `id`'s service is unless the person says otherwise.
pub fn default_base(id: &'static str) -> &'static str {
    match id {
        OPENROUTER => openrouter::BASE,
        _ => pastedev::BASE,
    }
}

/// Whether `id`'s service at `base` takes `token`: its own question.
pub fn verify(id: &'static str, base: &str, token: &Token) -> Result<Verified, IntegrationFailure> {
    match id {
        OPENROUTER => openrouter::verify(base, token),
        _ => pastedev::verify(base, token),
    }
}

/// What the daemon holds of one connected integration.
struct Entry {
    stored: Stored,
    /// The last use went wrong in a way the person should hear of.
    problem: Option<IntegrationFailure>,
}

pub struct Integrations {
    pub store: Store,
    entries: Mutex<BTreeMap<&'static str, Entry>>,
    /// Connecting and disconnecting one at a time, file and state together.
    pub(crate) writing: Mutex<()>,
}

/// A kept integration as the checks of a new one would take it: a file
/// edited by hand to `http://` elsewhere, or to a token no header holds, is
/// not used — the token would go out in the clear, or break the request.
fn usable(id: &'static str, stored: Stored) -> Option<Stored> {
    let token = Token::parse(stored.token.expose()).ok();
    let base = store::base_url(Some(&stored.base_url), default_base(id)).ok();
    match (token, base) {
        (Some(token), Some(base_url)) => Some(Stored { token, base_url, ..stored }),
        _ => {
            tracing::warn!(integration = id, "the kept token or its address does not pass the checks: not used");
            None
        }
    }
}

/// One of [`KNOWN`], as the static name.
pub fn known(id: &str) -> Result<&'static str, IntegrationFailure> {
    KNOWN.iter().copied().find(|known| *known == id).ok_or(IntegrationFailure::UnknownIntegration)
}

impl Integrations {
    /// What is kept on disk, as the last daemon left it.
    pub fn new(dirs: &Dirs) -> Integrations {
        let store = Store::new(&dirs.state);
        let entries = KNOWN
            .iter()
            .filter_map(|id| Some((*id, Entry { stored: usable(id, store.load(id)?)?, problem: None })))
            .collect();
        Integrations { store, entries: Mutex::new(entries), writing: Mutex::new(()) }
    }

    /// Every known integration as a client is told it.
    pub fn list(&self) -> Vec<IntegrationInfo> {
        let entries = self.entries.lock().unwrap();
        KNOWN
            .iter()
            .map(|id| match entries.get(id) {
                Some(entry) => IntegrationInfo {
                    id: id.to_string(),
                    connected: true,
                    account: entry.stored.account.clone(),
                    base_url: Some(entry.stored.base_url.clone()),
                    unverified: !entry.stored.verified,
                    problem: entry.problem.clone(),
                },
                None => IntegrationInfo {
                    id: id.to_string(),
                    connected: false,
                    account: None,
                    base_url: None,
                    unverified: false,
                    problem: None,
                },
            })
            .collect()
    }

    /// Whether something with tools for the agents is connected: the MCP
    /// server carries paste.dev.su's only (D404). OpenRouter is no tool —
    /// its key starts a session (D459) — and an empty server in every
    /// agent is what D404 ruled out.
    pub fn has_tools(&self) -> bool {
        self.entries.lock().unwrap().contains_key(PASTEDEV)
    }

    /// The token and the address of `id`, for one request.
    pub fn credentials(&self, id: &'static str) -> Option<(Token, String)> {
        self.entries.lock().unwrap().get(id).map(|entry| (entry.stored.token.clone(), entry.stored.base_url.clone()))
    }

    pub(crate) fn put(&self, id: &'static str, stored: Stored) {
        self.entries.lock().unwrap().insert(id, Entry { stored, problem: None });
    }

    pub(crate) fn forget(&self, id: &'static str) -> bool {
        self.entries.lock().unwrap().remove(id).is_some()
    }

    /// Whether this changed what clients are told. Only for the token in
    /// use still: one replaced meanwhile is not the one that failed.
    pub(crate) fn set_problem(&self, id: &'static str, token: &Token, problem: Option<IntegrationFailure>) -> bool {
        let mut entries = self.entries.lock().unwrap();
        match entries.get_mut(id) {
            Some(entry) if entry.stored.token == *token && entry.problem != problem => {
                entry.problem = problem;
                true
            }
            _ => false,
        }
    }
}
