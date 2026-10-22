//! Sessions that outlive the daemon (docs/plan/holders.md): what each
//! holder is told to keep, how the daemon leaves them for the next one, and
//! how it takes over the ones a daemon before it left.
//!
//! The holder keeps two blobs it never reads: the screen's snapshot, which
//! the session sends (`molf-session`), and the note below — the daemon's
//! own description of the session. The note is the daemon's format, free to
//! change from build to build; a note this build cannot read is a session
//! without a name at the end of the list, never a session lost.

use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use molf_proto::{Lifecycle, ProgramNotice, SessionId, Theme, Update};
use molf_session::{Pending, PtyId, Session};
use serde::{Deserialize, Serialize};

use super::Hub;
use crate::{
    agent::AgentTrack,
    cwd::CwdTrack,
    entry::{Entry, Meta},
    launch::Start,
};

/// A note at most this often per session: every change asks for one, and
/// output is a change — it moves how far the daemon has read.
const NOTE_EVERY: Duration = Duration::from_secs(1);

/// How long a program sees its size one row short (`Session::nudge`).
const NUDGE_FOR: Duration = Duration::from_millis(30);

/// The note's format.
const NOTE_VERSION: u32 = 1;

/// What the daemon says of a session to its holder.
#[derive(Serialize, Deserialize)]
struct Note {
    version: u32,
    order: u64,
    incarnation: u32,
    user_name: Option<String>,
    agent_name: Option<String>,
    cwd: PathBuf,
    title: String,
    cols: u16,
    rows: u16,
    agent: AgentTrack,
    theme: Option<Theme>,
    notice: Option<ProgramNotice>,
    /// How far into the program's output this daemon had read and acted
    /// on: what the next one feeds without answering or telling.
    read_until: u64,
}

impl Note {
    fn of(entry: &Entry, session: &Session) -> Vec<u8> {
        let meta = entry.meta.lock().unwrap();
        let note = NoteRef {
            version: NOTE_VERSION,
            order: entry.order,
            incarnation: entry.incarnation(),
            user_name: &meta.user_name,
            agent_name: &meta.agent_name,
            cwd: meta.cwd.cwd(),
            title: &meta.title,
            cols: meta.cols,
            rows: meta.rows,
            agent: &meta.agent,
            theme: &meta.theme,
            notice: &meta.notice,
            read_until: session.fed(),
        };
        serde_json::to_vec(&note).unwrap_or_default()
    }

    fn read(blob: &[u8]) -> Option<Self> {
        let note: Self = serde_json::from_slice(blob).ok()?;
        (note.version == NOTE_VERSION).then_some(note)
    }
}

/// `Note`, borrowed from the entry it is written from.
#[derive(Serialize)]
struct NoteRef<'a> {
    version: u32,
    order: u64,
    incarnation: u32,
    user_name: &'a Option<String>,
    agent_name: &'a Option<String>,
    cwd: &'a std::path::Path,
    title: &'a str,
    cols: u16,
    rows: u16,
    agent: &'a AgentTrack,
    theme: &'a Option<Theme>,
    notice: &'a Option<ProgramNotice>,
    read_until: u64,
}

impl Hub {
    /// Something about the session changed: its holder hears of it within
    /// the second. One timer per session at a time; a silent session asks
    /// for none.
    pub(crate) fn note_later(self: &Arc<Self>, entry: &Arc<Entry>) {
        if entry.note_due.swap(true, Ordering::AcqRel) {
            return;
        }
        let (hub, entry) = (Arc::downgrade(self), Arc::downgrade(entry));
        self.clock.after(NOTE_EVERY, move || {
            let (Some(_hub), Some(entry)) = (hub.upgrade(), entry.upgrade()) else { return };
            entry.note_due.store(false, Ordering::Release);
            if let Some(session) = entry.live() {
                session.note(&Note::of(&entry, &session));
            }
        });
    }

    /// The note, now: a session just started or taken over.
    pub(crate) fn note_now(&self, entry: &Entry) {
        if let Some(session) = entry.live() {
            session.note(&Note::of(entry, &session));
        }
    }

    /// Leaves for another daemon and keeps every session for it
    /// (holders.md, «Уход демона»): each holder gets the screen and the note
    /// as they are now, and is let go without a word. Clients hear
    /// `Restarting` and hold what is typed until the next daemon is up.
    pub fn restart(self: &Arc<Self>) {
        let entries = {
            let mut registry = self.registry.lock().unwrap();
            if registry.shutting_down {
                return;
            }
            registry.shutting_down = true;
            registry.tell_everyone(Update::Restarting);
            registry.all().cloned().collect::<Vec<Arc<Entry>>>()
        };
        for entry in &entries {
            if let Some(session) = entry.live() {
                session.checkpoint();
                session.note(&Note::of(entry, &session));
                session.abandon();
            }
        }
        tracing::info!(sessions = entries.len(), "restarting: the sessions stay with their holders");
        self.leave();
    }

    /// Lets every session go as a daemon that crashes does: no hangup, no
    /// release, no last note. For tests, which play the crash in-process.
    pub(crate) fn abandon_all(&self) {
        let entries = {
            let mut registry = self.registry.lock().unwrap();
            registry.shutting_down = true;
            registry.all().cloned().collect::<Vec<Arc<Entry>>>()
        };
        for entry in entries {
            if let Some(session) = entry.live() {
                session.abandon();
            }
        }
        self.leave();
    }

    /// Every program ended, no wait and no word to clients: the end of a
    /// test's daemon (`InProcess`).
    pub(crate) fn hang_up_all(&self) {
        let entries = self.registry.lock().unwrap().all().cloned().collect::<Vec<Arc<Entry>>>();
        for entry in entries {
            if let Some(session) = entry.live() {
                session.kill();
            }
        }
    }

    /// Takes over the sessions whose holders a daemon before this one left
    /// (holders.md, «Подхват при старте»), before any client is served.
    /// Every holder found is either taken or ended: none is left to live
    /// on unseen.
    pub fn adopt_holders(self: &Arc<Self>) {
        let dir = self.dirs.holders();
        let mut found: Vec<(PathBuf, u64, u32)> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter_map(|path| molf_hold::parse_socket_name(&path).map(|(id, pid)| (path, id, pid)))
            .collect();
        found.sort_by_key(|(_, id, _)| *id);
        // A stop was ending them when its daemon went: they stay ended.
        let stopping = self.dirs.stopping();
        if stopping.exists() {
            for (path, id, pid) in &found {
                tracing::info!(session = id, holder = pid, "ended: the daemon before was stopping");
                end_holder(path, *pid);
            }
            let _ = std::fs::remove_file(&stopping);
            return;
        }
        let mut taken: Vec<(Pending, Option<Note>)> = Vec::new();
        for (path, id, pid) in found {
            let pending = match Session::connect(&path) {
                Ok(pending) => pending,
                Err(error) => {
                    tracing::warn!(session = id, holder = pid, "holder not taken, ended: {error}");
                    end_holder(&path, pid);
                    continue;
                }
            };
            let taken_already = taken.iter().any(|(other, _)| other.id() == id);
            if pending.id() != id || taken_already || id == 0 || id >= 1 << 53 {
                tracing::warn!(session = id, holder = pid, said = pending.id(), "a holder of another name, ended");
                pending.hang_up();
                continue;
            }
            if let Some(exit) = pending.exit() {
                tracing::info!(session = id, ?exit, "ended while no daemon listened");
                pending.release();
                continue;
            }
            let note = Note::read(pending.note());
            if note.is_none() {
                tracing::warn!(session = id, "the holder's note is not readable: a session without a name");
            }
            taken.push((pending, note));
        }
        // The list's order is the order sessions were made in (S3); a
        // session without a note goes last.
        taken.sort_by_key(|(_, note)| note.as_ref().map_or(u64::MAX, |note| note.order));
        for (pending, note) in taken {
            self.adopt(pending, note);
        }
    }

    fn adopt(self: &Arc<Self>, pending: Pending, note: Option<Note>) {
        let id = SessionId(pending.id());
        let home = molf_platform::system::home().unwrap_or_else(|| PathBuf::from("/"));
        let order = note.as_ref().map_or(u64::MAX, |note| note.order);
        let (meta, incarnation, read_until) = match note {
            Some(note) => (
                Meta {
                    user_name: note.user_name,
                    agent_name: note.agent_name,
                    cwd: CwdTrack::new(note.cwd),
                    title: note.title,
                    lifecycle: Lifecycle::Running,
                    cols: note.cols,
                    rows: note.rows,
                    agent: note.agent,
                    notice: note.notice,
                    theme: note.theme,
                    ..Default::default()
                },
                note.incarnation.max(1),
                note.read_until,
            ),
            // Nothing known of what the daemon before had read: all of it is
            // taken for read, so nothing is answered twice.
            None => (
                Meta { cwd: CwdTrack::new(home.clone()), lifecycle: Lifecycle::Running, ..Default::default() },
                1,
                u64::MAX,
            ),
        };
        let start = Start {
            cwd: meta.cwd.cwd().to_path_buf(),
            program: None,
            args: Vec::new(),
            cols: meta.cols.max(2),
            rows: meta.rows.max(1),
            theme: meta.theme,
        };
        let entry = Entry::with_order(id, meta, order);
        entry.adopt_incarnation(&mut entry.meta.lock().unwrap(), incarnation);
        self.registry.lock().unwrap().register(entry.clone());
        let launch = self.launcher.launch(&self.config(), start);
        let listener = self.listener(&entry, incarnation);
        match Session::adopt(pending, PtyId(id.0), &launch, read_until, listener) {
            Ok(adopted) => {
                let session = Arc::new(adopted.session);
                if adopted.history_lost {
                    session.say(&self.words.history_lost);
                    session.nudge();
                    let nudged = session.clone();
                    self.clock.after(NUDGE_FOR, move || nudged.unnudge());
                }
                {
                    let mut meta = entry.meta.lock().unwrap();
                    meta.cols = session.size().cols;
                    meta.rows = session.size().rows;
                    if order == u64::MAX {
                        meta.cwd = CwdTrack::new(session.cwd());
                    }
                }
                entry.set_live(session, incarnation);
                self.note_now(&entry);
                let mut registry = self.registry.lock().unwrap();
                registry.list(id);
                drop(registry);
                tracing::info!(session = id.0, "taken over from its holder");
                self.request_pump();
                self.arm_proc_poll();
            }
            Err(error) => {
                tracing::warn!(session = id.0, "holder not taken: {error}");
                self.registry.lock().unwrap().remove(id);
            }
        }
    }
}

/// A holder this daemon does not take: SIGTERM by the pid in its name — the
/// same as a hangup to it — and its socket away, whether or not it answers.
/// Only to a process that is a holder: the name may be older than the pid's
/// present owner.
fn end_holder(path: &std::path::Path, pid: u32) {
    if is_holder(pid)
        && let Err(error) = molf_platform::process::leave("holder", pid)
    {
        tracing::debug!(holder = pid, "no SIGTERM: {error}");
    }
    let _ = std::fs::remove_file(path);
}

#[cfg(target_os = "linux")]
fn is_holder(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|comm| comm.trim() == "molf-hold")
}

#[cfg(windows)]
fn is_holder(pid: u32) -> bool {
    molf_platform::windows::inspect::image(pid)
        .and_then(|image| image.file_stem().map(|stem| stem.eq_ignore_ascii_case("molf-hold")))
        .unwrap_or(false)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn is_holder(pid: u32) -> bool {
    std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim().ends_with("molf-hold"))
}
