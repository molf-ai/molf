//! The integrations as clients hold them (D400): connected and forgotten
//! here, published through, and told to every subscriber whole — the list,
//! never a token. Lock order: `registry`, then the integrations' own; the
//! list a change tells is read under the registry lock, so the last change
//! told is the latest list.
//!
//! The requests to a service block for up to half a minute: everything here
//! that makes one is called from a thread of its own (`server::integrations`,
//! `ctl`, `molf-server mcp` through a connection), never with a lock held
//! across it.

use molf_proto::{CallError, IntegrationFailure, IntegrationInfo, PasteKind, Secret, StateChange};

use super::Hub;
use crate::integrations::{
    default_base, known, pastedev,
    store::{self, Stored, Token},
    verify,
};

fn failure(failure: IntegrationFailure) -> CallError {
    CallError::integration(failure)
}

impl Hub {
    pub fn integrations_list(&self) -> Vec<IntegrationInfo> {
        self.integrations.list()
    }

    /// The list, to everyone who holds the daemon's state.
    fn tell_integrations(&self) {
        let registry = self.registry.lock().unwrap();
        let list = self.integrations.list();
        registry.tell_changed(&StateChange { integrations: Some(list), ..Default::default() });
    }

    /// `ConnectIntegration`: the token checked with the service, kept, and
    /// told. A token the service refuses, or a service that cannot be
    /// reached, keeps nothing — the integration stays as it was.
    pub fn connect_integration(
        &self,
        id: &str,
        token: &Secret,
        base_url: Option<&str>,
    ) -> Result<Vec<IntegrationInfo>, CallError> {
        let id = known(id).map_err(failure)?;
        let token = Token::parse(token.expose()).map_err(failure)?;
        let base = store::base_url(base_url, default_base(id)).map_err(failure)?;
        let verified = verify(id, &base, &token).map_err(|refused| {
            tracing::info!(integration = id, base = %base, ?refused, "token not taken");
            failure(refused)
        })?;
        let stored = Stored {
            token,
            base_url: base.clone(),
            account: verified.account,
            verified: verified.verified,
            stored_at: now(),
        };
        {
            let _writing = self.integrations.writing.lock().unwrap();
            self.integrations.store.save(id, &stored).map_err(|error| {
                tracing::warn!(integration = id, "the token was not kept: {error}");
                failure(IntegrationFailure::Unreadable { detail: error.to_string() })
            })?;
            self.integrations.put(id, stored);
        }
        self.mirror_mcp();
        tracing::info!(integration = id, base = %base, verified = verified.verified, "connected");
        self.tell_integrations();
        Ok(self.integrations.list())
    }

    /// `DisconnectIntegration`: the token's file gone, and told.
    pub fn disconnect_integration(&self, id: &str) -> Result<Vec<IntegrationInfo>, CallError> {
        let id = known(id).map_err(failure)?;
        {
            let _writing = self.integrations.writing.lock().unwrap();
            self.integrations.store.remove(id).map_err(|error| {
                tracing::warn!(integration = id, "the token's file is still there: {error}");
                failure(IntegrationFailure::Unreadable { detail: error.to_string() })
            })?;
            if !self.integrations.forget(id) {
                return Ok(self.integrations.list());
            }
        }
        self.mirror_mcp();
        tracing::info!(integration = id, "disconnected");
        self.tell_integrations();
        Ok(self.integrations.list())
    }

    /// `PublishPaste` of text this daemon has: the page's address. A token
    /// the service no longer takes is said to every client — the settings
    /// page offers to connect again — and so is the first success after it.
    pub fn publish_paste(
        &self,
        content: &str,
        name: Option<&str>,
        kind: Option<PasteKind>,
    ) -> Result<String, CallError> {
        let id = known(molf_proto::PASTEDEV).map_err(failure)?;
        let (token, base) = self.integrations.credentials(id).ok_or(failure(IntegrationFailure::NotConnected))?;
        let kind = kind.unwrap_or_else(|| name.map_or(PasteKind::Code, PasteKind::for_file));
        let published = pastedev::publish(&base, &token, content, name, kind);
        let problem = match &published {
            Err(refused @ IntegrationFailure::Refused { status: 401 | 403, .. }) => Some(refused.clone()),
            _ => None,
        };
        // Only an answer about the token moves the problem: a success, or
        // its refusal. A megabyte too many, a busy service or a dropped
        // connection say nothing of it.
        let judged = published.is_ok() || problem.is_some();
        if judged && self.integrations.set_problem(id, &token, problem) {
            self.tell_integrations();
        }
        match published {
            Ok(url) => {
                tracing::info!(integration = id, bytes = content.len(), kind = kind.name(), "published");
                Ok(url)
            }
            Err(refused) => {
                tracing::info!(integration = id, ?refused, "not published");
                Err(failure(refused))
            }
        }
    }

    /// Agents get flof's MCP server while a service with tools for them is
    /// connected — paste.dev.su; OpenRouter has none (D459) — and
    /// `integrations.agents` allows it (D404): the file the shim looks for,
    /// there or not. Called whenever either changes, and at the start — a
    /// runtime directory may be new, or left by another build.
    pub fn mirror_mcp(&self) {
        // Decided and done under one lock: two of these at once — a
        // connection and daemon.json reread — must leave the later answer.
        let _writing = self.integrations.writing.lock().unwrap();
        let wanted = self.config().integrations.agents && self.integrations.has_tools();
        let done = if wanted {
            molf_agents::mcp::enable(&self.dirs.runtime)
        } else {
            molf_agents::mcp::disable(&self.dirs.runtime)
        };
        if let Err(error) = done {
            tracing::warn!(wanted, "the agents' MCP file is not as it should be: {error}");
        }
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs()).unwrap_or(0)
}
