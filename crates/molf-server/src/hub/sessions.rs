//! What clients ask of a session: start it, end it, name it, size it,
//! colour it (DM6, DM8, D289).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

use molf_proto::{CallError, ErrorCode, Lifecycle, RefusedReason, SessionId, SessionInfo, Spawn, Theme, Update};
use molf_session::Session;

use super::{Hub, random_u64};
use crate::{
    entry::{Entry, Meta},
    launch::{Launcher, Start},
    registry::{Registry, Removed},
};

/// Names of shells, for "a shell is in the foreground" (T14, D115): only
/// then does the kernel's idea of the folder mean the person's `cd` and not a
/// build tool's, and only then is closing the tab losing nothing.
/// By the program's name without its extension — `pwsh`, not `pwsh.exe` —
/// and on Windows without regard to case.
const SHELLS: &[&str] =
    &["sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "pwsh", "xonsh", "elvish", "powershell", "cmd"];

impl Hub {
    /// How sessions are started: what a window's hello tells it (D208).
    pub fn launcher(&self) -> &Launcher {
        &self.launcher
    }

    pub fn find(&self, id: SessionId) -> Result<Arc<Entry>, CallError> {
        self.registry.lock().unwrap().get(id).ok_or_else(|| CallError::new(ErrorCode::NoSuchSession))
    }

    pub fn entries(&self) -> Vec<Arc<Entry>> {
        self.registry.lock().unwrap().listed().cloned().collect()
    }

    /// `theme` is the creator's, with its client number: the first to
    /// answer the program's questions about colours (T11).
    pub fn spawn(self: &Arc<Self>, request: Spawn, theme: Option<(u64, Theme)>) -> Result<SessionInfo, CallError> {
        let cwd = existing_dir(request.cwd.as_path())?;
        let entry = {
            let mut registry = self.registry.lock().unwrap();
            if registry.shutting_down {
                return Err(CallError::refused(RefusedReason::ShuttingDown));
            }
            let entry = Entry::new(
                new_session_id(&registry),
                Meta {
                    user_name: request.name.filter(|n| !n.trim().is_empty()),
                    cwd: crate::cwd::CwdTrack::new(cwd.clone()),
                    cols: request.cols,
                    rows: request.rows,
                    theme: theme.map(|(_, theme)| theme),
                    ..Default::default()
                },
            );
            if let Some((client, _)) = theme {
                entry.theme_of.store(client, Ordering::Release);
            }
            // Registered before the pty exists: a program that exits at once
            // still finds the record its exit belongs to (DM6). Nobody is told
            // about the session until it has actually started.
            registry.register(entry.clone());
            entry
        };

        match self.start_process(&entry, cwd, request.program, request.args, Vec::new()) {
            Ok(()) => {
                let mut registry = self.registry.lock().unwrap();
                let info = entry.info();
                // The reader can finish before spawn lists the entry: an exit
                // already took the record out, and the row is not resurrected
                // (DM10).
                if registry.list(entry.id) {
                    registry.broadcast(Update::SessionAdded { session: info.clone() });
                    drop(registry);
                    self.keeping.add(&entry);
                }
                Ok(info)
            }
            Err(error) => {
                self.registry.lock().unwrap().remove(entry.id);
                Err(error)
            }
        }
    }

    /// A new pty and a new engine for this session: a new incarnation.
    /// `prelude` is what its engine shows before the program's first byte
    /// (a restored session's output, `restore.rs`).
    pub(super) fn start_process(
        self: &Arc<Self>,
        entry: &Arc<Entry>,
        cwd: PathBuf,
        program: Option<String>,
        args: Vec<String>,
        prelude: Vec<molf_session::Prelude>,
    ) -> Result<(), CallError> {
        // Checked again right at the start, and never replaced by home or `/`
        // (DM9): a shell in another folder than the one asked for is worse
        // than no shell.
        if !cwd.is_dir() {
            return Err(CallError::new(ErrorCode::Missing).with_message(format!("{} is not a folder", cwd.display())));
        }
        let config = self.config();
        let (incarnation, cols, rows, theme) = {
            let mut meta = entry.meta.lock().unwrap();
            let incarnation = entry.next_incarnation(&mut meta);
            meta.lifecycle = Lifecycle::Running;
            // The new shell may have no integration at all: its folder is
            // polled again until it speaks for itself (T14).
            meta.cwd.restart(cwd.clone());
            meta.agent.reset();
            // What the old program asked to see is not the new one's.
            meta.notice = None;
            meta.title.clear();
            (incarnation, meta.cols, meta.rows, meta.theme)
        };

        let start = Start { cwd, program, args, cols, rows, theme };
        let mut launch = self.launcher.launch(&config, start);
        launch.prelude = prelude;
        let listener = self.listener(entry, incarnation);
        match Session::spawn(molf_session::PtyId(entry.id.0), launch, listener) {
            Ok(session) => {
                entry.set_live(Arc::new(session), incarnation);
                // A program that prints nothing still has a place in the
                // list to keep.
                self.note_now(entry);
                self.request_pump();
                self.arm_proc_poll();
                Ok(())
            }
            Err(error) => {
                // The incarnation was counted for a process that never came:
                // a process of an earlier one must not stay as if it were it.
                entry.clear_live();
                entry.meta.lock().unwrap().lifecycle = Lifecycle::Failed { reason: error.to_string() };
                Err(CallError::failed(error.to_string()))
            }
        }
    }

    /// Where a session's events go. Holds neither the hub nor the entry: a
    /// session that is gone must not be kept by the reader of its dying pty.
    pub(super) fn listener(self: &Arc<Self>, entry: &Arc<Entry>, incarnation: u32) -> molf_session::Listener {
        let (hub, weak_entry) = (Arc::downgrade(self), Arc::downgrade(entry));
        Arc::new(move |_, event| {
            let (Some(hub), Some(entry)) = (hub.upgrade(), weak_entry.upgrade()) else { return };
            // A reader thread of the process that was here before a restart
            // may still be finishing; nothing it says concerns the new one.
            if entry.incarnation() == incarnation {
                hub.on_session_event(&entry, incarnation, event);
            }
        })
    }

    /// `Kill` with `if_idle` (D289, D302): refused, naming the program,
    /// while something other than a shell at its prompt is in the
    /// foreground.
    pub fn refuse_if_busy(&self, id: SessionId, incarnation: u32) -> Result<(), CallError> {
        let entry = self.find(id)?;
        let current = entry.incarnation();
        if current != incarnation {
            return Err(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current));
        }
        match self.running_program(&entry) {
            Some(program) => Err(CallError::program_running(program)),
            None => Ok(()),
        }
    }

    pub fn kill(self: &Arc<Self>, id: SessionId, incarnation: u32) -> Result<(), CallError> {
        let entry = self.find(id)?;
        let current = entry.incarnation();
        if current != incarnation {
            return Err(CallError::mismatch(ErrorCode::StaleIncarnation, incarnation, current));
        }
        // The person closed it: it does not come back (restore.md, step 4).
        self.keeping.kill(&entry);
        if let Some(session) = entry.live() {
            session.kill();
        }
        let mut registry = self.registry.lock().unwrap();
        // The process may have ended on its own in the meantime, and its
        // exit has then already removed the session and said so.
        if registry.remove(id) == Removed::Listed {
            registry.broadcast(Update::SessionRemoved { session: id });
        }
        drop(registry);
        entry.wake_watchers();
        self.consider_idle_exit();
        Ok(())
    }

    pub fn rename(self: &Arc<Self>, id: SessionId, name: Option<String>) -> Result<(), CallError> {
        let entry = self.find(id)?;
        entry.meta.lock().unwrap().user_name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        entry.kept_changed();
        self.changed(&entry);
        self.note_later(&entry);
        Ok(())
    }

    /// How many sessions run more than a shell at its prompt, and the first
    /// one's program: what Shut down daemon would end unasked (D302).
    pub fn programs_running(&self) -> Option<(u32, String)> {
        let running: Vec<String> = self.entries().iter().filter_map(|entry| self.running_program(entry)).collect();
        let first = running.first()?.clone();
        Some((running.len() as u32, first))
    }

    /// The program that ending this session would end besides a shell at
    /// its prompt (D289, D302), by its process name — empty when the
    /// process cannot be read. A pty with nothing in front at all has
    /// nothing left to lose.
    fn running_program(&self, entry: &Entry) -> Option<String> {
        let live = entry.live()?;
        let foreground = live.foreground()?;
        let shell = is_shell(&foreground.comm, self.config().terminal.shell.as_ref().map(|shell| shell.as_str()));
        // The session's own shell in front waits, marks or not: a shell
        // without integration is still the common case. Any other shell —
        // `nix develop`, `bash` in zsh — waits only where its marks say so,
        // since `bash script.sh` is a shell too. Marks alone are not
        // believed: `ssh` to a host with integration shows a prompt, and
        // the connection is what a yes would end.
        let idle = shell && (foreground.leader || live.at_prompt());
        (!idle).then(|| program_name(&foreground.comm))
    }

    /// The person looked (P36): the agent's state is seen, and a program's
    /// notice, having been seen, is gone.
    pub fn mark_seen(self: &Arc<Self>, id: SessionId) -> Result<(), CallError> {
        let entry = self.find(id)?;
        let changed = {
            let mut meta = entry.meta.lock().unwrap();
            meta.agent.mark_seen() | meta.notice.take().is_some()
        };
        if changed {
            self.changed(&entry);
            self.note_later(&entry);
        }
        Ok(())
    }

    /// The interactive client's geometry (DM8). Not written down: the next
    /// window to show the session sets its own.
    pub fn resize(&self, entry: &Entry, cols: u16, rows: u16) {
        if let Some(live) = entry.live() {
            live.resize(cols, rows);
        }
        let resized = {
            let mut meta = entry.meta.lock().unwrap();
            let resized = (meta.cols, meta.rows) != (cols, rows);
            meta.cols = cols;
            meta.rows = rows;
            resized
        };
        if resized {
            entry.kept_changed();
        }
        entry.dirty.store(true, Ordering::Release);
        self.request_pump();
    }

    /// What a program in the session is told its colours are when it asks
    /// (OSC 4, 10, 11): `client`'s theme (T11). Every client draws the
    /// screen in its own, but a program asks once and gets one answer, so
    /// one of them answers — whoever typed there last, as the size follows
    /// whoever typed last (MB3), or the session's creator before that.
    pub fn set_theme(&self, entry: &Entry, client: u64, theme: Theme) {
        entry.theme_of.store(client, Ordering::Release);
        {
            let mut meta = entry.meta.lock().unwrap();
            if meta.theme == Some(theme) {
                return;
            }
            meta.theme = Some(theme);
        }
        if let Some(live) = entry.live() {
            live.set_colors(crate::convert::to_rgb(theme.fg), crate::convert::to_rgb(theme.bg));
            live.set_palette(theme.ansi.map(crate::convert::to_rgb));
        }
        // What of the palette is the program's own is told apart from the
        // theme by value (`ghostty-vt`), so a frame may read otherwise now.
        entry.dirty.store(true, Ordering::Release);
        self.request_pump();
    }

    /// Puts a mark on absolute row `row` of a session's history (D330) —
    /// `Restored` on the blank row under output brought back after a
    /// reboot. The engine moves it with its row from then on, the holder
    /// keeps it beside the screen, and every client hears of it with the
    /// next frame. `false` when the session or the row is not there.
    pub fn mark(&self, id: SessionId, row: u64, kind: molf_session::MarkKind) -> bool {
        let Some(entry) = self.registry.lock().unwrap().get(id) else { return false };
        let Some(live) = entry.live() else { return false };
        if !live.mark(row, kind) {
            return false;
        }
        entry.dirty.store(true, Ordering::Release);
        self.request_pump();
        // The holder's copy carries it from now on: a daemon that adopts
        // the session puts it back.
        live.checkpoint();
        true
    }
}

/// Whether a process called `comm` is a shell: one of the known ones, or the
/// one daemon.json names.
pub(super) fn is_shell(comm: &str, configured: Option<&str>) -> bool {
    let same = |name: &str| if cfg!(windows) { name.eq_ignore_ascii_case(comm) } else { name == comm };
    SHELLS.iter().any(|shell| same(shell))
        || configured.is_some_and(|s| Path::new(s).file_stem().and_then(|n| n.to_str()).is_some_and(same))
}

/// A process name as the question shows it: the kernel keeps what the
/// program set, control characters included, and a name is one short line.
fn program_name(comm: &str) -> String {
    comm.chars().filter(|c| !c.is_control()).take(64).collect()
}

/// Random and below 2^53: see `SessionId`.
fn new_session_id(registry: &Registry) -> SessionId {
    loop {
        let id = SessionId(random_u64() & ((1 << 53) - 1));
        if id.0 != 0 && !registry.is_taken(id) {
            return id;
        }
    }
}

pub(super) fn canonical(path: &Path) -> Option<PathBuf> {
    molf_platform::system::canonical(path).ok()
}

/// `~` is the daemon's home: a phone cannot know it and asks for it by
/// name (spec/mobile.md, MB-4). Anything else is taken as written (DM11).
fn existing_dir(path: &Path) -> Result<PathBuf, CallError> {
    let not_a_folder =
        |path: &Path| CallError::new(ErrorCode::Missing).with_message(format!("{} is not a folder", path.display()));
    if path == Path::new("~") {
        // Canonical already, and `None` without `HOME` or with one that is
        // gone: then `~` itself is what is not a folder.
        return molf_platform::system::home().filter(|home| home.is_dir()).ok_or_else(|| not_a_folder(path));
    }
    match canonical(path) {
        Some(dir) if dir.is_dir() => Ok(dir),
        _ => Err(not_a_folder(path)),
    }
}
