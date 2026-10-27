//! Claude Code on OpenRouter (D459): `SpawnOpenRouter` — a terminal whose
//! environment is made here from the key the host keeps, `claude` typed at
//! its shell — and the same environment again for a session a restart
//! brings back (D296). What the session is apart from the hub is
//! `crate::openrouter`.
//!
//! The key is read from the integrations' store (D401) and goes into one
//! place, the new process's environment. It is never in the typed line, an
//! argument, `sessions.json`, a log line or anything a client is sent; no
//! `Born` or launch is ever printed with `{:?}`, which would show it.

use std::{path::PathBuf, sync::Arc};

use molf_proto::{CallError, ErrorCode, IntegrationFailure, OPENROUTER, SessionInfo, Theme, WirePath};

use super::{Hub, sessions::Born};
use crate::{
    entry::Meta,
    keep::KeptSession,
    openrouter::{self, Profile},
};

/// A kept session made OpenRouter's again: its environment and its mark;
/// `None` when it cannot be.
type Revived = Option<(Vec<(String, String)>, Profile)>;

/// What `SpawnOpenRouter` asks for.
pub struct Request {
    pub cwd: WirePath,
    pub model: String,
    pub small_model: String,
    pub flags: Vec<String>,
    pub cols: u16,
    pub rows: u16,
    pub name: Option<String>,
}

impl Hub {
    /// Claude Code's folder for OpenRouter on this host.
    pub(super) fn openrouter_dir(&self) -> PathBuf {
        openrouter::config_dir(&self.dirs.state)
    }

    /// Whether `meta`'s Claude Code is none of the accounts' business
    /// (`openrouter::outside_accounts`).
    pub(super) fn outside_accounts(&self, meta: &Meta) -> bool {
        openrouter::outside_accounts(meta, &self.openrouter_dir())
    }

    /// `SpawnOpenRouter`: the terminal, answered at once; `claude` is typed
    /// at its shell once that is at its prompt. A model or a flag that is
    /// not a plain word is refused before anything is made, and so is a
    /// host without the key.
    pub fn spawn_openrouter(
        self: &Arc<Self>,
        request: Request,
        theme: Option<(u64, Theme)>,
    ) -> Result<SessionInfo, CallError> {
        let Request { cwd, model, small_model, flags, cols, rows, name } = request;
        if !molf_proto::openrouter_model_ok(&model) || !molf_proto::openrouter_model_ok(&small_model) {
            return Err(CallError::new(ErrorCode::Unsupported).with_message("not a model's id"));
        }
        if !flags.iter().all(|flag| molf_proto::openrouter_flag_ok(flag)) {
            return Err(CallError::new(ErrorCode::Unsupported).with_message("not a plain word for claude"));
        }
        let cwd = super::sessions::existing_dir(cwd.as_path())?;
        let (key, base) = self
            .integrations
            .credentials(OPENROUTER)
            .ok_or_else(|| CallError::integration(IntegrationFailure::NotConnected))?;
        let dir = self.openrouter_dir();
        openrouter::prepare(&dir).map_err(|error| CallError::failed(format!("{}: {error}", dir.display())))?;
        let env = openrouter::env(&dir, &base, key.expose(), &model, &small_model);
        let entry = self.bear(
            Born {
                id: None,
                name,
                pinned: false,
                cwd,
                program: None,
                args: Vec::new(),
                env,
                cols,
                rows,
                restoring: false,
                profile: Some(Profile::OpenRouter { model: model.clone(), small_model }),
            },
            theme,
        )?;
        self.keep();
        tracing::info!(session = %entry.id, model = %model, "Claude Code on OpenRouter started");
        self.type_at_prompt(entry.clone(), "Claude Code on OpenRouter", move |shell| {
            openrouter::line(shell, &flags, &model)
        });
        Ok(entry.info())
    }

    /// How a kept session comes back if it is OpenRouter's — by its mark, or
    /// by a conversation in OpenRouter's folder: `None` when it is not;
    /// `Some(None)` when it is and cannot be, the key gone or no model of
    /// OpenRouter's to give it — a plain shell then, not Claude Code on the
    /// person's own account; else its environment and its mark.
    ///
    /// The models are the mark's: the environment it had before the
    /// restart, checked when it was started. Its run's own `--model` is not
    /// — a `claude --model opus` typed in the terminal by hand ran on
    /// OpenRouter's model, the alias mapped by this environment; put into
    /// every tier, it would have `/model` and subagents send Claude's own
    /// ids to OpenRouter, and the person pay for real Claude. Only a run in
    /// the folder without a mark is brought back on its last `--model`, and
    /// only on one of OpenRouter's.
    pub(super) fn openrouter_revival(&self, kept: &KeptSession) -> Option<Revived> {
        let dir = self.openrouter_dir();
        let in_folder = kept.claude.as_ref().is_some_and(|claude| crate::accounts::same_dir(&claude.account, &dir));
        if kept.profile.is_none() && !in_folder {
            return None;
        }
        let (model, small_model) = match &kept.profile {
            Some(Profile::OpenRouter { model, small_model }) => (model.clone(), small_model.clone()),
            // A run in the folder started by hand: its model for both.
            None => {
                let resumed = kept.claude.as_ref().and_then(|claude| openrouter::model_of(&claude.resume));
                match resumed.filter(|model| openrouter::routed(model)) {
                    Some(resumed) => (resumed.to_string(), resumed.to_string()),
                    None => {
                        tracing::warn!(
                            session = %molf_proto::SessionId(kept.id),
                            "OpenRouter's session has no model of OpenRouter's: back as a shell"
                        );
                        return Some(None);
                    }
                }
            }
        };
        if !molf_proto::openrouter_model_ok(&model) || !molf_proto::openrouter_model_ok(&small_model) {
            tracing::warn!(session = %molf_proto::SessionId(kept.id), "OpenRouter's session kept no model's id: back as a shell");
            return Some(None);
        }
        let Some((key, base)) = self.integrations.credentials(OPENROUTER) else {
            tracing::warn!(
                session = %molf_proto::SessionId(kept.id),
                "OpenRouter is no longer connected: the session comes back as a plain shell"
            );
            return Some(None);
        };
        if let Err(error) = openrouter::prepare(&dir) {
            tracing::warn!(session = %molf_proto::SessionId(kept.id), "OpenRouter's folder: {error}");
        }
        let env = openrouter::env(&dir, &base, key.expose(), &model, &small_model);
        Some(Some((env, Profile::OpenRouter { model, small_model })))
    }
}
