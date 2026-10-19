//! Sessions that outlive the daemon (D296): what is written down of them
//! as they change, and how a new daemon starts them again.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use molf_agents::Agent;
use molf_proto::SessionId;

use super::{Hub, sessions::Born};
use crate::{
    accounts::{account_of, moves, same_dir},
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
            if restore { registry.listed().filter_map(|entry| kept(entry)).collect() } else { Vec::new() }
        };
        writer.save_owned(Kept { version: <Kept as molf_platform::persist::Versioned>::VERSION, sessions });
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
            let revival = keep::revival(&session, default_account.as_deref(), is_shell);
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
                    if let Some((account, args)) = revival.typed {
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
        let spawned = std::thread::Builder::new().name("type-at-prompt".into()).spawn(move || {
            let Some(hub) = hub.upgrade() else { return };
            let Some(session) = entry.live() else { return };
            let configured = hub.config().terminal.shell;
            let configured = configured.as_ref().map(|shell| shell.as_str());
            drop(hub);
            let deadline = Instant::now() + SHELL_UP;
            let mut shell = None;
            let mut quiet = (session.meta().bytes, Instant::now());
            while Instant::now() < deadline && session.is_alive() {
                std::thread::sleep(Duration::from_millis(50));
                if shell.is_none() {
                    shell = session
                        .foreground()
                        .filter(|front| front.leader && super::sessions::is_shell(&front.comm, configured))
                        .map(|front| front.comm);
                }
                let bytes = session.meta().bytes;
                if bytes != quiet.0 {
                    quiet = (bytes, Instant::now());
                } else if bytes > 0 && shell.is_some() && quiet.1.elapsed() >= SHELL_QUIET {
                    break;
                }
            }
            let Some(shell) = shell else {
                tracing::warn!(session = %entry.id, what, "not typed: no shell came up");
                return;
            };
            let line = line(&shell);
            if session.write(format!("{line}\r").as_bytes()).is_err() {
                tracing::warn!(session = %entry.id, what, "not typed: the session ended");
            }
        });
        if let Err(error) = spawned {
            tracing::warn!(what, "not typed, no thread for it: {error}");
        }
    }
}

/// What is written down of one session; nothing for one whose process
/// never started.
fn kept(entry: &Entry) -> Option<KeptSession> {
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
    })
}
