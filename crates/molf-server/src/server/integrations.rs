//! The integration calls (D400). Listing is answered at once; connecting
//! asks the service and publishing sends to it, so each of those runs on a
//! thread of its own and answers through the outbox, as `Transcribe` does —
//! the connection's own thread goes on carrying keystrokes.

use std::sync::Arc;

use molf_proto::{Call, CallError, CallResult, IntegrationFailure, PasteKind, PasteSource};

use super::Connection;
use crate::{
    contain::contain,
    git::{self, Repo},
    hub::Hub,
    integrations::pastedev,
};

impl Connection {
    /// `None`: the thread answers.
    pub(super) fn integration(&self, id: u32, call: Call) -> Option<CallResult> {
        if let Call::ListIntegrations = call {
            return Some(CallResult::Integrations { list: self.hub.integrations_list() });
        }
        let hub = Arc::clone(&self.hub);
        let outbox = self.outbox.clone();
        let spawned = std::thread::Builder::new().name("integration".into()).spawn(move || {
            // A service's answer read: a shape not foreseen ends the call,
            // not the daemon (D343).
            let result = contain("integration", || answer(&hub, call))
                .unwrap_or_else(|| CallResult::Error(CallError::failed("the daemon failed at this integration call")));
            outbox.reply(id, result);
        });
        match spawned {
            Ok(_) => None,
            Err(error) => Some(CallResult::Error(CallError::failed(format!("no thread for the request: {error}")))),
        }
    }
}

fn answer(hub: &Arc<Hub>, call: Call) -> CallResult {
    let listed = |list| CallResult::Integrations { list };
    let result = match call {
        Call::ConnectIntegration { id, token, base_url } => {
            hub.connect_integration(&id, &token, base_url.as_deref()).map(listed)
        }
        Call::DisconnectIntegration { id } => hub.disconnect_integration(&id).map(listed),
        Call::PublishPaste { source, name, kind } => publish(hub, source, name, kind),
        other => Err(CallError::failed(format!("not an integration call: {other:?}"))),
    };
    result.unwrap_or_else(CallResult::Error)
}

fn publish(
    hub: &Arc<Hub>,
    source: PasteSource,
    name: Option<String>,
    kind: Option<PasteKind>,
) -> Result<CallResult, CallError> {
    let (content, name) = match source {
        PasteSource::Text { content } => (content, name),
        PasteSource::Diff { session, path } => {
            let content = diff(hub, session, path.as_deref())?;
            // A patch reads as code; named for what it is about.
            let name = name.or_else(|| Some(diff_name(path.as_deref())));
            (content, name)
        }
    };
    hub.publish_paste(&content, name.as_deref(), kind).map(|url| CallResult::Published { url })
}

/// The changes of the repository `session`'s folder is in: of `path`, or
/// all of them. A diff that would be cut is refused rather than published
/// half — a reader of the page would take it for the whole.
fn diff(hub: &Hub, session: molf_proto::SessionId, path: Option<&str>) -> Result<String, CallError> {
    let entry = hub.find(session)?;
    let cwd = entry.meta.lock().unwrap().cwd.cwd().to_path_buf();
    let env = git::session_env(hub, &cwd);
    let repo = Repo::open(&cwd, env).map_err(CallError::git)?;
    let too_large = |limit: usize| CallError::integration(IntegrationFailure::TooLarge { limit: limit as u64 });
    let text = match path {
        // The one file's diff the panel shows, cut where the panel cuts it.
        Some(path) => {
            let diff = repo.diff(path, None).map_err(CallError::git)?;
            if diff.truncated {
                return Err(too_large(molf_proto::MAX_DIFF_BYTES));
            }
            diff.text
        }
        None => {
            let (text, truncated) = repo.diff_all(pastedev::LIMIT).map_err(CallError::git)?;
            if truncated {
                return Err(too_large(pastedev::LIMIT));
            }
            text
        }
    };
    if text.trim().is_empty() {
        return Err(CallError::integration(IntegrationFailure::Empty));
    }
    Ok(text)
}

/// `src/a.rs.diff`, or `changes.diff` for all of them.
fn diff_name(path: Option<&str>) -> String {
    match path {
        Some(path) => format!("{path}.diff"),
        None => "changes.diff".to_string(),
    }
}
