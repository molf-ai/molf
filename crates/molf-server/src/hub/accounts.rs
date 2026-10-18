//! The Claude Code accounts as clients hold them, and the sessions that
//! follow a change of account (D295).
//!
//! The choice is the host's: a window or a paired phone (D340) sends
//! `SetAccount` and shows what comes back. Every Claude Code session of
//! this host that is not on the new account moves to it — stopped at its
//! prompt, its conversation copied where the account looks for it, and
//! started again with `--resume` in the same terminal by a line typed at its
//! shell. One in the middle of a turn moves when the turn ends: a turn is
//! never cut short.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use molf_agents::Agent;
use molf_proto::{CallError, ClaudeAccount, ErrorCode, Move, MoveFailure, MoveState, SessionId, StateChange, WirePath};

use super::Hub;
use crate::{
    accounts::{self, Accounts, account_of, moves, same_dir},
    entry::Entry,
};

/// How long Claude Code has to stop once asked: its `SessionEnd` hooks run
/// first, ours given two seconds of them.
const STOP_WAIT: Duration = Duration::from_secs(15);

/// How long the shell has to come back to its prompt after the agent ends.
const SHELL_WAIT: Duration = Duration::from_secs(5);

/// A moment for the prompt to be drawn before the line is typed: typed
/// sooner, the terminal's own echo may show it twice.
const PROMPT_SETTLE: Duration = Duration::from_millis(150);

/// Where a session's Claude Code is, against the active account.
enum Place {
    /// No Claude Code run of ours in the session.
    Nowhere,
    /// A run, its conversation not said yet.
    Unknown,
    /// On the active account, or nowhere a move could take it from.
    Here,
    Elsewhere,
}

/// What came of one attempt to move a session.
enum Moved {
    Done,
    /// A turn began meanwhile: it moves when that one ends.
    NotNow,
    /// Nothing to move any more: the agent ended, the session is gone, or
    /// it is already on the account.
    Gone,
    Failed(MoveFailure),
}

impl Hub {
    pub fn accounts(&self) -> &Accounts {
        &self.accounts
    }

    /// Whether a window or a paired phone is there to show the accounts:
    /// what the usage is asked for (`accounts::poll`, D340).
    pub fn has_viewers(&self) -> bool {
        self.registry.lock().unwrap().has_viewers()
    }

    /// The accounts' usage, now.
    pub fn refresh_usage(&self) {
        self.accounts.refresh();
    }

    /// Starts the thread that keeps the accounts current, and puts the
    /// choice where the shim reads it: the runtime directory may be new.
    /// The usage is asked of the service, or of the stand-in
    /// `MOLF_USAGE_URL` names on this machine.
    pub fn start_accounts(self: &Arc<Self>) {
        self.start_accounts_asking(accounts::usage::chosen());
    }

    /// `start_accounts` with the usage asked at `url`: a test's listener.
    pub(crate) fn start_accounts_asking(self: &Arc<Self>, url: String) {
        if let Some(home) = &self.accounts.home {
            let found = accounts::discover(home, 0);
            let chosen = self.accounts.choice.read();
            if let Some(active) = accounts::active(&found, chosen.as_deref())
                && let Err(error) = self.accounts.choice.mirror(&active.dir, active.default)
            {
                tracing::warn!("the Claude Code account is not where the shim reads it: {error}");
            }
        }
        let (hub, wake) = (Arc::downgrade(self), self.accounts.wake.clone());
        std::thread::Builder::new()
            .name("accounts".into())
            .spawn(move || accounts::poll::run(hub, wake, url))
            .expect("accounts thread");
    }

    /// What the poller found: told to every subscriber that holds
    /// something else. `active` is the active account's directory and
    /// whether it is the default.
    pub fn publish_accounts(&self, list: Vec<ClaudeAccount>, active: Option<(PathBuf, bool)>) {
        let registry = self.registry.lock().unwrap();
        let mut shown = self.accounts.shown.lock().unwrap();
        let mut next = molf_proto::Accounts {
            list,
            active: active.map(|(dir, _)| WirePath::new(dir)).unwrap_or_default(),
            moves: shown.moves.clone(),
        };
        next.moves.retain(|m| registry.contains(m.session));
        if *shown != next {
            *shown = next.clone();
            registry.tell_changed(&StateChange { accounts: Some(next), ..Default::default() });
        }
    }

    /// `SetAccount`: new runs start on `dir` from now on, and the sessions
    /// already running follow.
    pub fn set_account(self: &Arc<Self>, dir: &Path) -> Result<(), CallError> {
        {
            let registry = self.registry.lock().unwrap();
            let mut shown = self.accounts.shown.lock().unwrap();
            let Some(account) = shown.list.iter().find(|a| same_dir(a.dir.as_path(), dir)) else {
                return Err(CallError::new(ErrorCode::Missing).with_message("no such Claude Code account here"));
            };
            let (dir, default) = (account.dir.clone(), account.default);
            self.accounts.choice.write(dir.as_path(), default).map_err(|error| CallError::failed(error.to_string()))?;
            tracing::info!(account = %dir.display(), "Claude Code account chosen");
            shown.active = dir;
            // A new choice starts the moves over: what failed to reach the
            // last account may reach this one. Not a move under way: its
            // thread finishes it, and then looks where the choice is now.
            shown.moves.retain(|m| m.state == MoveState::Moving);
            registry.tell_changed(&StateChange { accounts: Some(shown.clone()), ..Default::default() });
        }
        for entry in self.entries() {
            self.revisit_move(&entry, true);
        }
        self.accounts.wake.raise();
        Ok(())
    }

    /// Whether `entry`'s Claude Code should move now, later, or not at all.
    /// `switched`: the account was just chosen — a session not listed among
    /// the moves is looked at too; otherwise only one waiting for its turn
    /// to end. Called on every hook, so it decides from what is held.
    pub(super) fn revisit_move(self: &Arc<Self>, entry: &Arc<Entry>, switched: bool) {
        let (active, pending) = {
            let shown = self.accounts.shown.lock().unwrap();
            let pending = shown.moves.iter().find(|m| m.session == entry.id).map(|m| m.state.clone());
            (shown.active.clone(), pending)
        };
        if active.is_empty() {
            return;
        }
        match pending {
            // Its own thread is on it; the hooks of the run being stopped
            // are no news to it.
            Some(MoveState::Moving) => return,
            // Failed here: stays failed until the next choice.
            Some(MoveState::Failed { .. }) if !switched => return,
            None if !switched => return,
            _ => {}
        }
        let (place, idle) = {
            let meta = entry.meta.lock().unwrap();
            let place = match (meta.agent.running(), meta.agent.conversation()) {
                (Some(Agent::Claude), None) => Place::Unknown,
                (Some(Agent::Claude), Some(conversation)) => match account_of(&conversation.transcript) {
                    Some(from) if !same_dir(from, active.as_path()) => Place::Elsewhere,
                    _ => Place::Here,
                },
                _ => Place::Nowhere,
            };
            (place, meta.agent.idle())
        };
        match (place, idle) {
            // A run whose `SessionStart` has said `Started` and not yet
            // which conversation: the next hook says. Chosen just now, it
            // is waited for like a turn.
            (Place::Unknown, _) if switched => self.set_move(entry.id, Some(MoveState::AfterTurn)),
            (Place::Unknown, _) => {}
            (Place::Here | Place::Nowhere, _) => self.set_move(entry.id, None),
            (Place::Elsewhere, false) => self.set_move(entry.id, Some(MoveState::AfterTurn)),
            (Place::Elsewhere, true) => self.start_move(entry.clone(), active.0),
        }
    }

    /// What clients hold of one session's move; `None` takes it out.
    fn set_move(&self, session: SessionId, state: Option<MoveState>) {
        let registry = self.registry.lock().unwrap();
        let mut shown = self.accounts.shown.lock().unwrap();
        let before = shown.moves.clone();
        shown.moves.retain(|m| m.session != session);
        if let Some(state) = state {
            shown.moves.push(Move { session, state });
        }
        if shown.moves != before {
            registry.tell_changed(&StateChange { accounts: Some(shown.clone()), ..Default::default() });
        }
    }

    fn start_move(self: &Arc<Self>, entry: Arc<Entry>, to: PathBuf) {
        let session = entry.id;
        self.set_move(session, Some(MoveState::Moving));
        let hub = self.clone();
        let spawned = std::thread::Builder::new().name("move".into()).spawn(move || {
            let default =
                hub.accounts.shown.lock().unwrap().list.iter().any(|a| a.default && same_dir(a.dir.as_path(), &to));
            let outcome = hub.carry_move(&entry, &to, default);
            match outcome {
                Moved::Done => {
                    tracing::info!(session = %entry.id, account = %to.display(), "Claude Code moved");
                    // Chosen again while it moved: it moves on once the run
                    // just started there says which conversation it is.
                    let chosen = hub.accounts.shown.lock().unwrap().active.clone();
                    let again = !same_dir(chosen.as_path(), &to);
                    hub.set_move(entry.id, again.then_some(MoveState::AfterTurn));
                }
                Moved::Gone => hub.set_move(entry.id, None),
                Moved::NotNow => hub.set_move(entry.id, Some(MoveState::AfterTurn)),
                Moved::Failed(why) => {
                    tracing::warn!(session = %entry.id, ?why, "Claude Code not moved");
                    hub.set_move(entry.id, Some(MoveState::Failed { why }));
                }
            }
        });
        if let Err(error) = spawned {
            tracing::warn!("no thread to move a session on: {error}");
            self.set_move(session, Some(MoveState::Failed { why: MoveFailure::DidNotStop }));
        }
    }

    /// One move, start to end, on its own thread: blocks for as long as
    /// Claude Code takes to stop.
    fn carry_move(&self, entry: &Entry, to: &Path, default: bool) -> Moved {
        // What runs, as of now: a turn may have begun since it was decided.
        let (incarnation, run, conversation) = {
            let meta = entry.meta.lock().unwrap();
            let (Some(run), Some(conversation)) = (meta.agent.run(), meta.agent.conversation()) else {
                return Moved::Gone;
            };
            if meta.agent.running() != Some(Agent::Claude) {
                return Moved::Gone;
            }
            if !meta.agent.idle() {
                return Moved::NotNow;
            }
            (entry.incarnation(), run.to_string(), conversation.clone())
        };
        match account_of(&conversation.transcript) {
            None => return Moved::Failed(MoveFailure::NoTranscript),
            Some(from) if same_dir(from, to) => return Moved::Gone,
            Some(_) => {}
        }
        let Some(pid) = molf_agents::run_pid(&run) else { return Moved::Failed(MoveFailure::DidNotStop) };
        let Some(session) = entry.live().filter(|s| s.is_alive()) else { return Moved::Gone };
        // Claude Code in front, started by something that will take the
        // terminal back: a shell, which the line is then typed at. Claude
        // Code as the session's own program has no prompt to come back to;
        // in front of something else — tmux, ssh — it is not ours to type at.
        match session.foreground() {
            Some(front) if front.pid as u32 == pid && !front.leader => {}
            _ => return Moved::Failed(MoveFailure::NoShell),
        }
        let argv = molf_session::arguments(pid as i32).unwrap_or_default();
        let args = match Agent::Claude.resume_args(&argv, &self.dirs.runtime, &conversation.id) {
            Some(Ok(args)) => args,
            Some(Err(molf_agents::Unresumable::NotInteractive)) => {
                return Moved::Failed(MoveFailure::NotInteractive);
            }
            None => return Moved::Gone,
        };
        if !conversation.transcript.is_file() {
            return Moved::Failed(MoveFailure::NoTranscript);
        }
        // Copied once before anything is stopped: a full disk or a folder
        // nobody may write is found out while the agent still runs.
        if let Err(error) = moves::copy_conversation(&conversation.transcript, to) {
            return Moved::Failed(MoveFailure::Copy { detail: error.to_string() });
        }
        {
            let meta = entry.meta.lock().unwrap();
            if !meta.agent.idle() || meta.agent.run() != Some(run.as_str()) {
                return Moved::NotNow;
            }
        }
        if let Err(error) = molf_platform::process::leave("claude", pid) {
            tracing::debug!(pid, "stopping Claude Code: {error}");
        }
        if !wait(STOP_WAIT, || molf_platform::process::gone(pid)) {
            return Moved::Failed(MoveFailure::DidNotStop);
        }
        // And again now that it has stopped: its last lines were written
        // after the first copy. Should this one fail, it starts again where
        // it was rather than not at all.
        let (to, default, failed) = match moves::copy_conversation(&conversation.transcript, to) {
            Ok(_) => (to.to_path_buf(), default, None),
            Err(error) => {
                let from = account_of(&conversation.transcript).map(Path::to_path_buf).unwrap_or_default();
                let was_default = self
                    .accounts
                    .shown
                    .lock()
                    .unwrap()
                    .list
                    .iter()
                    .any(|a| a.default && same_dir(a.dir.as_path(), &from));
                (from, was_default, Some(MoveFailure::Copy { detail: error.to_string() }))
            }
        };
        let configured = self.config().terminal.shell;
        let configured = configured.as_ref().map(|shell| shell.as_str());
        let mut shell = None;
        let back = wait(SHELL_WAIT, || {
            shell = session
                .foreground()
                .filter(|front| front.leader && super::sessions::is_shell(&front.comm, configured))
                .map(|front| front.comm);
            shell.is_some()
        });
        let Some(shell) = shell.filter(|_| back) else { return Moved::Failed(MoveFailure::NoShell) };
        if entry.incarnation() != incarnation {
            return Moved::Gone;
        }
        std::thread::sleep(PROMPT_SETTLE);
        let line = moves::command_line(&shell, &to, default, &args);
        if session.write(format!("{line}\r").as_bytes()).is_err() {
            return Moved::Gone;
        }
        match failed {
            Some(why) => Moved::Failed(why),
            None => Moved::Done,
        }
    }
}

/// Polls `done` until it says so or `limit` is up.
fn wait(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
