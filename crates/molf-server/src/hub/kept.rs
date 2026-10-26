//! Sessions that outlive the daemon (D296): what is written down of them
//! as they change, and how a new daemon starts them again.

use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use molf_agents::Agent;
use molf_proto::{AgentState, SessionId, StateChange, Update};

use super::{Hub, sessions::Born};
use crate::{
    accounts::{account_of, moves, same_dir, startup},
    entry::Entry,
    keep::{self, Kept, KeptClaude, KeptSession},
};

/// How long a new shell has to come up before a line — Claude Code, a
/// login — is typed at it.
const SHELL_UP: Duration = Duration::from_secs(10);

/// The shell's startup files have printed their last once its output holds
/// still this long; a line typed sooner may be eaten by one that reads.
const SHELL_QUIET: Duration = Duration::from_millis(300);

impl Hub {
    /// From now on, every change of the sessions is written down.
    pub fn start_keeping(&self, writer: molf_platform::persist::Writer) {
        *self.keeper.lock().unwrap() = Some(writer);
    }

    /// Writes down the sessions as they are now — none with
    /// `terminal.restore` off. Not while the daemon stops: its ends are not
    /// the person's, and what the last change wrote is what comes back.
    /// Lock order: `keeper`, then `registry`, then an entry's `meta`.
    pub fn keep(&self) {
        let keeper = self.keeper.lock().unwrap();
        let Some(writer) = keeper.as_ref() else { return };
        let restore = self.config().terminal.restore;
        let sessions = {
            let registry = self.registry.lock().unwrap();
            if registry.shutting_down {
                return;
            }
            if restore { registry.listed().filter_map(|entry| kept(entry, false)).collect() } else { Vec::new() }
        };
        writer.save_owned(Kept { version: <Kept as molf_platform::persist::Versioned>::VERSION, sessions });
    }

    /// Freeze the last live statuses before shutdown's hooks can erase them.
    pub(super) fn begin_shutdown(&self) -> Option<Vec<Arc<Entry>>> {
        let keeper = self.keeper.lock().unwrap();
        let mut registry = self.registry.lock().unwrap();
        if registry.shutting_down {
            return None;
        }
        registry.shutting_down = true;
        if let Some(writer) = keeper.as_ref() {
            let sessions = if self.config().terminal.restore {
                registry.listed().filter_map(|entry| kept(entry, true)).collect()
            } else {
                Vec::new()
            };
            writer.save_owned(Kept { version: <Kept as molf_platform::persist::Versioned>::VERSION, sessions });
        }
        registry.tell_everyone(Update::ShuttingDown);
        let entries = registry.all().cloned().collect();
        drop(registry);
        if let Some(writer) = keeper.as_ref() {
            writer.flush();
        }
        Some(entries)
    }

    /// What is still on its way to the disk, written now: the daemon is
    /// leaving.
    pub fn flush_kept(&self) {
        if let Some(writer) = self.keeper.lock().unwrap().as_ref() {
            writer.flush();
        }
    }

    /// Starts again what the last daemon left, in its order. A folder that
    /// is gone is home; a session whose process cannot start is let go.
    pub fn restore(self: &Arc<Self>, sessions: Vec<KeptSession>) {
        if sessions.is_empty() {
            return;
        }
        if !self.config().terminal.restore {
            tracing::info!(count = sessions.len(), "sessions not restored: terminal.restore is off");
            // Forgotten now, not brought back the day it is on again.
            self.keep();
            return;
        }
        let home = self.accounts.home.clone();
        let default_account = home.as_ref().map(|home| home.join(".claude"));
        let configured = self.config().terminal.shell;
        let configured = configured.as_ref().map(|shell| shell.as_str());
        let is_shell = |name: &str| super::sessions::is_shell(name, configured);
        for mut session in sessions {
            let cwd = Some(session.cwd.clone())
                .filter(|cwd| cwd.is_dir())
                .or_else(|| home.clone().filter(|home| home.is_dir()));
            let Some(cwd) = cwd.and_then(|cwd| molf_platform::system::canonical(cwd).ok()) else {
                tracing::warn!(session = %SessionId(session.id), "not restored: neither its folder nor home is there");
                continue;
            };
            let mut revival = keep::revival(&session, default_account.as_deref(), is_shell);
            // OpenRouter's (D459): its environment again from the key kept
            // now, or a plain shell when there is none to make it from.
            let profile = match self.openrouter_revival(&session) {
                None => None,
                Some(Some((env, profile))) => {
                    crate::openrouter::overlay(&mut revival.env, env);
                    Some(profile)
                }
                Some(None) => {
                    revival = keep::Revival { program: None, args: Vec::new(), env: Vec::new(), typed: None };
                    None
                }
            };
            let continuing = session.mid_turn
                && session.claude.is_some()
                && (revival.typed.is_some() || revival.env.iter().any(|(key, _)| key == "MOLF_CLAUDE_ACCOUNT"));
            let typed = revival.typed.is_some();
            let born = Born {
                id: Some(SessionId(session.id)),
                name: session.name.clone(),
                pinned: session.pinned,
                cwd,
                program: revival.program,
                args: revival.args,
                env: revival.env,
                cols: 80,
                rows: 24,
                restoring: continuing,
                profile,
            };
            match self.bear(born, None) {
                Ok(entry) => {
                    // Upload numbers are reused after startup clears the files;
                    // replaying an old path could send somebody else's image.
                    for message in &mut session.queue.items {
                        if message.attachments.iter().any(|a| a.path.as_path().starts_with(self.dirs.uploads_dir())) {
                            message.delivery_failed = true;
                        }
                    }
                    entry.meta.lock().unwrap().queue = session.queue;
                    self.changed(&entry);
                    tracing::info!(session = %entry.id, claude = session.claude.is_some(), "session restored");
                    if continuing {
                        self.restore_claude(entry, session.claude.unwrap(), typed);
                    } else if let Some((account, args)) = revival.typed {
                        let default = default_account.as_deref().is_some_and(|d| same_dir(d, &account));
                        self.type_at_prompt(entry, "Claude Code", move |shell| {
                            moves::claude_line(shell, &account, default, &args)
                        });
                    }
                }
                Err(error) => tracing::warn!(session = %SessionId(session.id), "not restored: {error}"),
            }
        }
        self.keep();
    }

    /// A line typed at a new session's shell once it is at its prompt, on
    /// a thread of its own: Claude Code at a restored shell, as a move types
    /// it (`accounts::moves`), or a new account's login (D372). `line`
    /// makes it for the shell that came up; `what` names it in the log.
    pub(super) fn type_at_prompt(
        self: &Arc<Self>,
        entry: Arc<Entry>,
        what: &'static str,
        line: impl FnOnce(&str) -> String + Send + 'static,
    ) {
        let hub = Arc::downgrade(self);
        let epoch = entry.input_epoch.load(Ordering::Acquire);
        let incarnation = entry.incarnation();
        let spawned = std::thread::Builder::new().name("type-at-prompt".into()).spawn(move || {
            let Some(hub) = hub.upgrade() else { return };
            let Some(session) = entry.live() else { return };
            if !hub.type_at_shell(&entry, &session, incarnation, epoch, line) {
                tracing::warn!(session = %entry.id, what, "not typed: shell startup ended or input intervened");
            }
        });
        if let Err(error) = spawned {
            tracing::warn!(what, "not typed, no thread for it: {error}");
        }
    }

    fn type_at_shell(
        &self,
        entry: &Entry,
        session: &molf_session::Session,
        incarnation: u32,
        epoch: u64,
        line: impl FnOnce(&str) -> String,
    ) -> bool {
        let configured = self.config().terminal.shell;
        let configured = configured.as_ref().map(|shell| shell.as_str());
        let deadline = Instant::now() + SHELL_UP;
        let mut quiet = (session.meta().bytes, Instant::now());
        let mut shell = None;
        while Instant::now() < deadline && session.is_alive() {
            if entry.incarnation() != incarnation || entry.input_epoch.load(Ordering::Acquire) != epoch {
                return false;
            }
            shell =
                session.foreground().filter(|front| front.leader && super::sessions::is_shell(&front.comm, configured));
            let bytes = session.meta().bytes;
            if bytes != quiet.0 {
                quiet = (bytes, Instant::now());
            } else if bytes > 0 && quiet.1.elapsed() >= SHELL_QUIET && shell.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Some configured shells never print a prompt; D296 still starts
        // their saved command after the bounded shell wait.
        let Some(shell) = shell else { return false };
        let _meta = entry.meta.lock().unwrap();
        if entry.incarnation() != incarnation
            || entry.input_epoch.load(Ordering::Acquire) != epoch
            || !session.is_alive()
        {
            return false;
        }
        session.write(format!("{}\r", line(&shell.comm)).as_bytes()).is_ok()
    }

    fn restore_claude(self: &Arc<Self>, entry: Arc<Entry>, claude: KeptClaude, typed: bool) {
        let hub = self.clone();
        let target = entry.clone();
        let incarnation = entry.incarnation();
        // Zero belongs to the new Entry, even if a client typed before this thread starts.
        let epoch = 0;
        let spawned = std::thread::Builder::new().name("restore-claude".into()).spawn(move || {
            let continued = (|| {
                let session = target.live()?;
                let before = if typed { startup::screen(&session) } else { String::new() };
                if typed {
                    let default =
                        hub.accounts.home.as_ref().is_some_and(|home| same_dir(&home.join(".claude"), &claude.account));
                    if !hub.type_at_shell(&target, &session, incarnation, epoch, |shell| {
                        moves::claude_line(shell, &claude.account, default, &claude.resume)
                    }) {
                        return None;
                    }
                }
                let conversation = claude.resume.windows(2).find(|args| args[0] == "--resume")?.get(1)?;
                let run = hub.finish_claude_startup(
                    &target,
                    &session,
                    super::account_startup::Startup {
                        account: &claude.account,
                        conversation,
                        args: &claude.resume,
                        incarnation,
                        epoch,
                        before: &before,
                    },
                )?;
                hub.continue_claude(
                    &target,
                    &session,
                    super::account_startup::Continuation {
                        run: &run,
                        account: &claude.account,
                        incarnation,
                        epoch,
                        text: startup::RESTART_CONTINUATION,
                        require_selected_account: false,
                    },
                )
                .then_some(())
            })()
            .is_some();
            if continued {
                let mut registry = hub.registry.lock().unwrap();
                let folder = target.meta.lock().unwrap().cwd.cwd().to_path_buf().into();
                registry.restarted.push(molf_proto::RestartedSession {
                    event: super::random_u64(),
                    session: target.id,
                    folder,
                });
                registry
                    .tell_changed(&StateChange { restarted: Some(registry.restarted.clone()), ..Default::default() });
                tracing::info!(session = %target.id, "restored Claude turn continued");
            } else {
                tracing::warn!(session = %target.id, "restored Claude turn was not continued");
            }
            hub.finish_restore(&target);
        });
        if let Err(error) = spawned {
            tracing::warn!(session = %entry.id, "no thread for restored continuation: {error}");
            self.finish_restore(&entry);
        }
    }

    fn finish_restore(self: &Arc<Self>, entry: &Arc<Entry>) {
        entry.meta.lock().unwrap().restoring = false;
        self.revisit_move(entry, false);
        self.drain_queue(entry);
    }
}

/// What is written down of one session; nothing for one whose process
/// never started.
fn kept(entry: &Entry, stopping: bool) -> Option<KeptSession> {
    let meta = entry.meta.lock().unwrap();
    if !meta.lifecycle.is_running() && meta.queue.items.is_empty() {
        return None;
    }
    // Claude Code's only, by name: a Codex conversation, should its hooks
    // ever say one, is no `<dir>/projects/…` file to resume on an account
    // (D371).
    let claude = (meta.agent.running() == Some(Agent::Claude)).then(|| meta.agent.conversation()).flatten().and_then(
        |conversation| {
            Some(KeptClaude {
                account: account_of(&conversation.transcript)?.to_path_buf(),
                resume: conversation.resume.clone()?,
            })
        },
    );
    Some(KeptSession {
        id: entry.id.0,
        name: meta.user_name.clone(),
        cwd: meta.cwd.cwd().to_path_buf(),
        pinned: meta.pinned,
        program: meta.program.clone(),
        args: meta.args.clone(),
        claude,
        queue: meta.queue.clone(),
        // Working only: an agent Waiting asked the person something, and a
        // "continue" after the restart would go on without their answer.
        mid_turn: stopping && meta.agent.info().is_some_and(|agent| agent.state == AgentState::Working),
        profile: meta.profile.clone(),
    })
}
