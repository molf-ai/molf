//! Sessions that outlive the daemon: what each
//! holder is told to keep, how the daemon leaves them for the next one, and
//! how it takes over the ones a daemon before it left.
//!
//! The holder keeps two blobs it never reads: the screen's snapshot, which
//! the session sends (`molf-session`), and the note below — the daemon's
//! own description of the session. The note is the daemon's format, free to
//! change from build to build; a note this build cannot read is a session
//! without a name at the end of the list, never a session lost.

use std::{path::PathBuf, sync::Arc, time::Duration};

use molf_proto::{Lifecycle, ProgramNotice, SessionId, Theme, Update};
use molf_session::{Pending, PtyId, Refused, Session};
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

/// What taking the holders over found that the sessions on disk must not
/// be brought back over.
pub struct Adoption {
    /// Holders left running for a newer daemon (item 4): theirs stay theirs.
    pub left: Vec<u64>,
    /// Programs that ended while no daemon listened (item 7).
    pub ended: Vec<u64>,
}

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
        entry.read(|meta| {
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
        })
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
        if !entry.owe_note() {
            return;
        }
        let (hub, entry) = (Arc::downgrade(self), Arc::downgrade(entry));
        self.clock.after(NOTE_EVERY, move || {
            let (Some(_hub), Some(entry)) = (hub.upgrade(), entry.upgrade()) else { return };
            entry.note_taken();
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

    /// Whether every holder has its session's note as the session is now:
    /// none is owed. Asked on the clock's thread, which writes the owed
    /// ones, so the answer never falls between a note taken and its going.
    /// For tests, which wait for this before they play a crash.
    pub(crate) fn noted(&self) -> bool {
        let entries = self.entries();
        let (asked, answer) = std::sync::mpsc::channel();
        self.clock.after(Duration::ZERO, move || {
            let _ = asked.send(!entries.iter().any(|entry| entry.note_owed()));
        });
        answer.recv().unwrap_or(false)
    }

    /// Leaves for another daemon and keeps every session for it:
    /// each holder gets the screen and the note
    /// as they are now, and is let go without a word. Clients hear
    /// `Restarting` and hold what is typed until the next daemon is up.
    /// Whether it did: a daemon already on its way out goes its own way.
    pub fn restart(self: &Arc<Self>) -> bool {
        let entries = {
            let mut registry = self.registry.lock().unwrap();
            if registry.shutting_down {
                return false;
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
        true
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

    /// Takes over the sessions whose holders a daemon before this one left,
    /// before any client is served. Each name in `runtime/h` is
    /// connected to, and the connection decides — never a pid, never a
    /// guess from the name:
    ///
    /// 1. nobody listens — the name of a holder gone: removed;
    /// 2. another user's: left alone;
    /// 3. took the connection and said nothing in time: ended through it;
    /// 4. needs a newer daemon: left running and said — never hung
    ///    up over a version;
    /// 5. the daemon before was stopping: hung up;
    /// 6. an id taken already, or none a session can have: hung up;
    /// 7. its program ended while no daemon listened: released;
    /// 8. the rest taken, in the order they were made.
    ///
    /// Returns what the sessions on disk must not be brought back over.
    pub fn adopt_holders(self: &Arc<Self>) -> Adoption {
        let mut found: Vec<PathBuf> = std::fs::read_dir(self.dirs.holders())
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| molf_hold::is_holder_name(path))
            .collect();
        // Any order is right; this one is the same from run to run.
        found.sort();
        // A stop was ending them when its daemon went: they stay ended.
        let stopping = self.dirs.stopping().exists();
        let within = self.timing.holder_hello;
        let mut newer = Vec::new();
        let mut ended = Vec::new();
        let mut taken: Vec<(Pending, Option<Note>)> = Vec::new();
        for path in found {
            let holder = path.display();
            let pending = match Session::connect(&path, within) {
                Ok(pending) => pending,
                Err(Refused::Stale(error)) => {
                    tracing::debug!("{holder}: nobody listens ({error}), the name removed");
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                Err(Refused::Stranger) => {
                    tracing::warn!("{holder}: a holder of another user, left alone");
                    continue;
                }
                Err(Refused::Silent(silent)) => {
                    match silent.end() {
                        Ok(()) => tracing::warn!("{holder}: said nothing within {within:?}, ended"),
                        Err(error) => tracing::warn!("{holder}: said nothing within {within:?}, not ended: {error}"),
                    }
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                Err(Refused::Newer(hello)) => {
                    tracing::info!(
                        session = hello.id,
                        min_daemon = hello.min_daemon,
                        "{holder}: needs a newer daemon, left running"
                    );
                    newer.push(hello.id);
                    continue;
                }
                Err(Refused::Broken(error, connection)) => {
                    tracing::warn!("{holder}: broke the protocol, hung up: {error}");
                    connection.hang_up();
                    continue;
                }
                Err(Refused::Io(error)) => {
                    tracing::warn!("{holder}: no greeting, left alone: {error}");
                    continue;
                }
            };
            let id = pending.id();
            if stopping {
                tracing::info!(session = id, "hung up: the daemon before was stopping");
                pending.hang_up();
                continue;
            }
            let taken_already = taken.iter().any(|(other, _)| other.id() == id);
            if taken_already || id == 0 || id >= 1 << 53 {
                tracing::warn!(session = id, "{holder}: an id no session here can have, hung up");
                pending.hang_up();
                continue;
            }
            if let Some(exit) = pending.exit() {
                tracing::info!(session = id, ?exit, "ended while no daemon listened");
                pending.release();
                // It ended by itself: not brought back, and its record goes
                // as an exit's would.
                ended.push(id);
                continue;
            }
            let note = Note::read(pending.note());
            if note.is_none() {
                tracing::warn!(session = id, "the holder's note is not readable: a session without a name");
            }
            taken.push((pending, note));
        }
        if stopping {
            let _ = std::fs::remove_file(self.dirs.stopping());
        }
        self.registry.lock().unwrap().set_newer_sessions(newer.len() as u32);
        // The list's order is the order sessions were made in; a
        // session without a note goes last.
        taken.sort_by_key(|(_, note)| note.as_ref().map_or(u64::MAX, |note| note.order));
        for (pending, note) in taken {
            self.adopt(pending, note);
        }
        for id in &ended {
            self.keeping.forget(*id);
        }
        Adoption { left: newer, ended }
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
        let entry = Entry::taken_over(id, meta, order, incarnation);
        self.registry.lock().unwrap().register(entry.clone());
        let launch = self.launcher.shape(&self.config(), start);
        let listener = self.listener(&entry, incarnation);
        match Session::adopt(pending, PtyId(id.0), &launch, read_until, listener) {
            Ok(adopted) => {
                let session = Arc::new(adopted.session);
                // The engine's screen started clean, the mark that says so
                // on its first row (`Session::adopt`); the program is made
                // to draw itself again over it.
                if adopted.history_lost {
                    session.nudge();
                    let nudged = session.clone();
                    self.clock.after(NUDGE_FOR, move || nudged.unnudge());
                }
                // Without a note the folder is the one the process is in.
                let cwd = (order == u64::MAX).then(|| session.cwd());
                entry.set_adopted(session, incarnation, cwd);
                self.note_now(&entry);
                let mut registry = self.registry.lock().unwrap();
                registry.list(id);
                drop(registry);
                self.keeping.add(&entry);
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
