//! The agents' accounts as clients hold them — Claude Code's (D295) and
//! Codex's (D370) — and the sessions that follow a change of Claude Code
//! account.
//!
//! The choice is the host's: a window or a paired phone (D340) sends
//! `SetAccount` or `SetProjectAccount` and shows what comes back. A folder
//! override wins over the host default (D452). An affected session moves
//! to its effective account — stopped at its
//! prompt, its conversation copied where the account looks for it, and
//! started again with `--resume` in the same terminal by a line typed at its
//! shell. One in the middle of a turn moves when the turn ends: a turn is
//! never cut short.
//!
//! A Codex session does not move (D371): the choice is written where the
//! shim reads it, and the next `codex` started anywhere on the host takes
//! it. The moves here read Claude Code's side only, and only Claude Code's
//! runs: should Codex's hooks ever say which conversation a run is in, it
//! must not reach them.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use molf_agents::Agent;
use molf_proto::{
    Account, CallError, ErrorCode, Move, MoveFailure, MoveState, Provider, SessionId, StateChange, WirePath,
};

use super::Hub;
use crate::{
    accounts::{self, Accounts, account_of, moves, poll::UsageUrls, same_dir},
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
    Done {
        continued: bool,
    },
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

    /// Starts the thread that keeps the accounts current, and puts each
    /// choice where the shim reads it: the runtime directory may be new.
    /// The usage is asked of the services, or of the stand-ins
    /// `MOLF_USAGE_URL` and `MOLF_CODEX_USAGE_URL` name on this machine.
    pub fn start_accounts(self: &Arc<Self>) {
        self.start_accounts_asking(UsageUrls::chosen());
    }

    /// `start_accounts` with the usage asked at `urls`: a test's listeners.
    pub(crate) fn start_accounts_asking(self: &Arc<Self>, urls: UsageUrls) {
        if let Some(home) = &self.accounts.home {
            for provider in Provider::ALL {
                let side = self.accounts.side(provider);
                if let Err(error) = side.projects.lock().unwrap().mirror(Some(home)) {
                    tracing::warn!(?provider, "project accounts are not where the shim reads them: {error}");
                }
                let found = accounts::discover(provider, home, 0);
                let chosen = side.choice.read();
                if let Some(active) = accounts::active(&found, chosen.as_deref())
                    && let Err(error) = side.choice.mirror(&active.dir, active.default)
                {
                    tracing::warn!(?provider, "the account is not where the shim reads it: {error}");
                }
            }
        }
        let (hub, wake) = (Arc::downgrade(self), self.accounts.wake.clone());
        std::thread::Builder::new()
            .name("accounts".into())
            .spawn(move || accounts::poll::run(hub, wake, urls))
            .expect("accounts thread");
    }

    /// What the poller found of `provider`'s accounts: told to every
    /// subscriber that holds something else. `active` is the active
    /// account's directory and whether it is the default.
    pub fn publish_accounts(self: &Arc<Self>, provider: Provider, list: Vec<Account>, active: Option<(PathBuf, bool)>) {
        let registry = self.registry.lock().unwrap();
        let mut shown = self.accounts.side(provider).shown.lock().unwrap();
        let mut next = molf_proto::Accounts {
            list,
            active: active.map(|(dir, _)| WirePath::new(dir)).unwrap_or_default(),
            folders: shown.folders.clone(),
            moves: shown.moves.clone(),
            automatic: shown.automatic.clone(),
            auto_switch_blocked: shown.auto_switch_blocked.clone(),
        };
        // A manual choice may have landed while the poller was fetching.
        if let Some(chosen) = self.accounts.side(provider).choice.read()
            && let Some(account) = next.list.iter().find(|a| same_dir(a.dir.as_path(), &chosen))
        {
            next.active = account.dir.clone();
        }
        next.moves.retain(|m| registry.contains(m.session));
        if *shown != next {
            *shown = next.clone();
            registry.tell_changed(&StateChange::of_accounts(provider, next));
        }
        drop(shown);
        drop(registry);
        self.auto_switch(provider, accounts::automatic::now());
    }

    /// Whether the automatic switch needs the usage asked now: a session
    /// runs the provider's agent on one of the person's accounts. Claude
    /// Code on OpenRouter (D459) spends none of them.
    pub fn automatic_usage_needed(&self, provider: Provider) -> bool {
        self.auto_switch_at(provider) > 0.0
            && self.entries().iter().any(|entry| {
                let meta = entry.meta.lock().unwrap();
                meta.agent.running() == Some(accounts::agent(provider))
                    && !(provider == Provider::Claude && self.outside_accounts(&meta))
            })
    }

    fn auto_switch_at(&self, provider: Provider) -> f32 {
        let config = self.config();
        match provider {
            Provider::Claude => config.accounts.auto_switch_at.get(),
            Provider::Codex => config.accounts.codex_auto_switch_at.get(),
        }
    }

    pub(super) fn auto_switch(self: &Arc<Self>, provider: Provider, now: u64) {
        use accounts::automatic::{Cooldown, Decision, decide};
        let threshold = self.auto_switch_at(provider);
        let side = self.accounts.side(provider);
        let mut policy = side.automatic.lock().unwrap();
        if policy.writer.is_none() {
            return;
        }
        let entries = self.entries();
        let registry = self.registry.lock().unwrap();
        let mut shown = side.shown.lock().unwrap();
        let before = shown.clone();
        shown.folders.project_limits = accounts::automatic::project_limits(&shown, threshold, now);
        let mut switched = false;
        match decide(&shown, &policy.history.cooldowns, threshold, now) {
            Decision::None => shown.auto_switch_blocked = None,
            Decision::Blocked(reason) => shown.auto_switch_blocked = Some(reason),
            Decision::Switch { mut reason, until } => {
                let mut moving = Vec::new();
                if provider == Provider::Claude {
                    for entry in &entries {
                        let mut meta = entry.meta.lock().unwrap();
                        // OpenRouter's (D459) is on no account to switch from.
                        if meta.agent.running() == Some(Agent::Claude)
                            && !self.outside_accounts(&meta)
                            && shown.project_for(meta.cwd.cwd()).is_none()
                            && meta.agent.conversation().is_some_and(|c| {
                                account_of(&c.transcript).is_some_and(|from| !same_dir(from, reason.to.as_path()))
                            })
                        {
                            meta.move_working_run = meta
                                .agent
                                .info()
                                .filter(|a| a.state == molf_proto::AgentState::Working)
                                .and_then(|_| meta.agent.run().map(str::to_owned));
                            moving.push(molf_proto::AutomaticMove {
                                session: entry.id,
                                folder: meta.cwd.cwd().into(),
                                continued: None,
                            });
                        }
                    }
                }
                reason.moves = moving.into();
                policy.history.cooldowns.retain(|c| c.until > now && c.dir != reason.from);
                policy.history.cooldowns.push(Cooldown { dir: reason.from.clone(), until });
                // The exclusion reaches disk before the choice: a crash
                // between the two must not reopen a just-exhausted account.
                if !policy.save() {
                    tracing::warn!(?provider, "automatic account switch skipped: history was not saved");
                    return;
                }
                let to = reason.to.clone();
                match choose(side, &mut shown, to.as_path(), Some(reason)) {
                    Ok(()) => switched = true,
                    Err(error) => {
                        // The choice's persistent file may have changed
                        // even if writing its runtime mirror failed.
                        tracing::warn!(?provider, "automatic account switch failed: {error}");
                    }
                }
            }
        }
        if *shown != before {
            registry.tell_changed(&StateChange::of_accounts(provider, shown.clone()));
        }
        drop(shown);
        drop(registry);
        drop(policy);
        if switched {
            self.follow_account_choice(provider);
        }
    }

    fn follow_account_choice(self: &Arc<Self>, provider: Provider) {
        if provider == Provider::Claude {
            for entry in self.entries() {
                let cwd = entry.meta.lock().unwrap().cwd.cwd().to_path_buf();
                if self.accounts.claude.shown.lock().unwrap().project_for(&cwd).is_none() {
                    self.revisit_move(&entry, true);
                }
            }
        }
        self.accounts.wake.raise();
    }

    /// `SetAccount`: new runs of `provider` start on `dir` from now on.
    /// Claude Code's sessions already running follow; Codex's keep theirs
    /// (D371).
    pub fn set_account(self: &Arc<Self>, provider: Provider, dir: &Path) -> Result<(), CallError> {
        let side = self.accounts.side(provider);
        {
            let registry = self.registry.lock().unwrap();
            let mut shown = side.shown.lock().unwrap();
            choose(side, &mut shown, dir, None)?;
            registry.tell_changed(&StateChange::of_accounts(provider, shown.clone()));
        }
        if provider == Provider::Claude {
            for entry in self.entries() {
                entry.meta.lock().unwrap().move_working_run = None;
            }
        }
        self.follow_account_choice(provider);
        Ok(())
    }

    pub fn set_project_account(
        self: &Arc<Self>,
        provider: Provider,
        folder: &Path,
        account: Option<&Path>,
    ) -> Result<(), CallError> {
        if !folder.is_absolute() || folder.components().any(|c| c == std::path::Component::ParentDir) {
            return Err(CallError::failed("project folder must be absolute without parent components"));
        }
        // The shim uses pwd -P, and the daemon observes physical cwd paths.
        // A removed folder can still have its mapping cleared.
        let folder = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.components().collect());
        let side = self.accounts.side(provider);
        {
            let registry = self.registry.lock().unwrap();
            let mut shown = side.shown.lock().unwrap();
            let account = account
                .map(|dir| {
                    shown
                        .list
                        .iter()
                        .find(|a| same_dir(a.dir.as_path(), dir))
                        .map(|a| a.dir.clone())
                        .ok_or_else(|| CallError::new(ErrorCode::Missing).with_message("no such account here"))
                })
                .transpose()?;
            let mut next = shown.folders.projects.clone();
            next.retain(|p| p.folder.as_path() != folder);
            if let Some(account) = account {
                next.push(molf_proto::ProjectAccount { folder: WirePath::new(&folder), account });
            }
            next.sort_by(|a, b| a.folder.cmp(&b.folder));
            let mut projects = side.projects.lock().unwrap();
            projects.write(next.clone()).map_err(|error| CallError::failed(error.to_string()))?;
            let mirrored = projects.mirror(self.accounts.home.as_deref());
            shown.folders.projects = next;
            shown.folders.project_limits =
                accounts::automatic::project_limits(&shown, self.auto_switch_at(provider), accounts::automatic::now());
            registry.tell_changed(&StateChange::of_accounts(provider, shown.clone()));
            mirrored.map_err(|error| {
                tracing::warn!(?provider, "project accounts mirror not written: {error}");
                CallError::failed(error.to_string())
            })?;
        }
        tracing::info!(?provider, folder = %folder.display(), "project account chosen");
        if provider == Provider::Claude {
            for entry in self.entries() {
                let cwd = entry.meta.lock().unwrap().cwd.cwd().to_path_buf();
                let affected = cwd.starts_with(&folder)
                    && self
                        .accounts
                        .claude
                        .shown
                        .lock()
                        .unwrap()
                        .project_for(&cwd)
                        .is_none_or(|p| !p.folder.as_path().starts_with(&folder) || p.folder.as_path() == folder);
                if affected {
                    entry.meta.lock().unwrap().move_working_run = None;
                    self.revisit_move(&entry, true);
                }
            }
        }
        self.accounts.wake.raise();
        Ok(())
    }

    pub(super) fn session_account(&self, entry: &Entry) -> WirePath {
        let cwd = entry.meta.lock().unwrap().cwd.cwd().to_path_buf();
        self.accounts.claude.shown.lock().unwrap().account_for(&cwd).clone()
    }

    /// Whether `entry`'s Claude Code should move now, later, or not at all.
    /// `switched`: the account was just chosen — a session not listed among
    /// the moves is looked at too; otherwise only one waiting for its turn
    /// to end. Called on every hook, so it decides from what is held.
    pub(super) fn revisit_move(self: &Arc<Self>, entry: &Arc<Entry>, switched: bool) {
        let active = self.session_account(entry);
        let pending = {
            let shown = self.accounts.claude.shown.lock().unwrap();
            shown.moves.iter().find(|m| m.session == entry.id).map(|m| m.state.clone())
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
                // Claude Code on OpenRouter (D459): no account of the
                // person's is its, so none is anywhere else.
                (Some(Agent::Claude), _) if self.outside_accounts(&meta) => Place::Here,
                (Some(Agent::Claude), None) => Place::Unknown,
                (Some(Agent::Claude), Some(conversation)) => match account_of(&conversation.transcript) {
                    Some(from) if !same_dir(from, active.as_path()) => Place::Elsewhere,
                    _ => Place::Here,
                },
                _ => Place::Nowhere,
            };
            (place, meta.agent.idle() && !meta.restoring)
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
    fn set_move(self: &Arc<Self>, session: SessionId, state: Option<MoveState>) {
        let finished = state.is_none();
        let registry = self.registry.lock().unwrap();
        let mut shown = self.accounts.claude.shown.lock().unwrap();
        let before = shown.moves.clone();
        shown.moves.retain(|m| m.session != session);
        if let Some(state) = state {
            shown.moves.push(Move { session, state });
        }
        if shown.moves != before {
            registry.tell_changed(&StateChange { accounts: Some(shown.clone()), ..Default::default() });
        }
        drop(shown);
        drop(registry);
        if finished && let Ok(entry) = self.find(session) {
            self.drain_queue(&entry);
        }
    }

    fn start_move(self: &Arc<Self>, entry: Arc<Entry>, to: PathBuf) {
        let session = entry.id;
        self.set_move(session, Some(MoveState::Moving));
        let hub = self.clone();
        let spawned = std::thread::Builder::new().name("move".into()).spawn(move || {
            let default = hub
                .accounts
                .claude
                .shown
                .lock()
                .unwrap()
                .list
                .iter()
                .any(|a| a.default && same_dir(a.dir.as_path(), &to));
            let outcome = hub.carry_move(&entry, &to, default);
            match outcome {
                Moved::Done { continued } => {
                    tracing::info!(session = %entry.id, account = %to.display(), "Claude Code moved");
                    // Chosen again while it moved: it moves on once the run
                    // just started there says which conversation it is.
                    let chosen = hub.session_account(&entry);
                    let again = !same_dir(chosen.as_path(), &to);
                    if !again {
                        hub.complete_automatic_move(&entry, &to, continued);
                    }
                    hub.set_move(entry.id, again.then_some(MoveState::AfterTurn));
                    if again {
                        hub.revisit_move(&entry, false);
                    }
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
    fn carry_move(self: &Arc<Self>, entry: &Arc<Entry>, to: &Path, default: bool) -> Moved {
        // What runs, as of now: a turn may have begun since it was decided.
        let (incarnation, run, conversation) = {
            let meta = entry.meta.lock().unwrap();
            let (Some(run), Some(conversation)) = (meta.agent.run(), meta.agent.conversation()) else {
                return Moved::Gone;
            };
            if meta.agent.running() != Some(Agent::Claude) || self.outside_accounts(&meta) {
                return Moved::Gone;
            }
            if !meta.agent.idle() {
                return Moved::NotNow;
            }
            (entry.incarnation(), run.to_string(), conversation.clone())
        };
        let continue_turn = entry.meta.lock().unwrap().move_working_run.as_deref() == Some(&run);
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
        let continue_turn = continue_turn || accounts::startup::interrupted(&conversation.transcript);
        // And again now that it has stopped: its last lines were written
        // after the first copy. Should this one fail, it starts again where
        // it was rather than not at all.
        let (to, default, failed) = match moves::copy_conversation(&conversation.transcript, to) {
            Ok(_) => (to.to_path_buf(), default, None),
            Err(error) => {
                let from = account_of(&conversation.transcript).map(Path::to_path_buf).unwrap_or_default();
                let was_default = self
                    .accounts
                    .claude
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
        let before = accounts::startup::screen(&session);
        let epoch = entry.input_epoch.load(std::sync::atomic::Ordering::Acquire);
        let line = moves::claude_line(&shell, &to, default, &args);
        if session.write(format!("{line}\r").as_bytes()).is_err() {
            return Moved::Gone;
        }
        let Some(run) = self.finish_claude_startup(
            entry,
            &session,
            super::account_startup::Startup {
                account: &to,
                conversation: &conversation.id,
                args: &args,
                incarnation,
                epoch,
                before: &before,
            },
        ) else {
            return Moved::Failed(failed.unwrap_or(MoveFailure::Startup));
        };
        if let Some(why) = failed {
            return Moved::Failed(why);
        }
        let again = !same_dir(self.session_account(entry).as_path(), &to);
        if continue_turn
            && !again
            && !self.continue_claude(
                entry,
                &session,
                super::account_startup::Continuation {
                    run: &run,
                    account: &to,
                    incarnation,
                    epoch,
                    text: accounts::startup::CONTINUATION,
                    require_selected_account: true,
                },
            )
        {
            return Moved::Failed(MoveFailure::Startup);
        }
        entry.meta.lock().unwrap().move_working_run = (continue_turn && again).then_some(run);
        Moved::Done { continued: continue_turn && !again }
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

fn choose(
    side: &accounts::Side,
    shown: &mut molf_proto::Accounts,
    dir: &Path,
    automatic: Option<molf_proto::AutomaticSwitch>,
) -> Result<(), CallError> {
    let Some(account) = shown.list.iter().find(|a| same_dir(a.dir.as_path(), dir)) else {
        return Err(CallError::new(ErrorCode::Missing).with_message("no such account here"));
    };
    side.choice.write(account.dir.as_path(), account.default).map_err(|error| CallError::failed(error.to_string()))?;
    tracing::info!(account = %account.dir.display(), automatic = automatic.is_some(), "account chosen");
    shown.active = account.dir.clone();
    shown.automatic = automatic;
    shown.auto_switch_blocked = None;
    Ok(())
}
