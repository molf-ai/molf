//! The daemon's side of sessions on disk (D327–D336, spec/daemon.md
//! DM12–DM12e): the writer every session is handed to, and what its state
//! means for the person — the `HistoryNotWritten` condition (D330).
//!
//! `molf-restore` knows how to write, read and seal; this decides when. A
//! session is handed to the writer when it appears (started, taken over,
//! brought back), and the hub marks it on output and on every change of
//! what it comes back with. What deletes a record is the person closing the
//! session (`Kill`) and its program ending by itself; nothing else — a
//! holder hung up during adoption (DM18 items 5 and 6) or a tab hidden while
//! its program runs (S3a) leaves it as it is.

use std::{
    path::Path,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use molf_proto::{About, Condition, ConditionKind, Remedy, activity::Kind};
use molf_restore::{Captured, Config, Key, OnDisk, Record, Saved, Store, Writer};
use molf_session::MarkKind;
use molf_settings::DaemonSettings;

use crate::{entry::Entry, hub::Hub, timing::Timing};

/// How long a stop or a `SIGTERM` waits for the marked sessions to be
/// written: what a shutdown leaves of the last five seconds.
pub const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// The three settings, as last applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    pub restore: bool,
    pub keep_output: bool,
    pub lines: u64,
}

impl Wanted {
    fn of(config: &DaemonSettings) -> Self {
        Self {
            restore: config.sessions.restore,
            keep_output: config.sessions.keep_output,
            lines: u64::from(config.sessions.keep_output_lines),
        }
    }
}

/// Under one lock: whether a session is kept is decided against the
/// settings it was decided under, so a session started while `restore` is
/// turned off can never slip onto the disk after the rest was deleted.
struct State {
    wanted: Wanted,
    /// Why the last write failed — the key file among what is written —
    /// until one passes.
    failing: Option<String>,
}

pub struct Keeping {
    store: Store,
    writer: Mutex<Option<Writer>>,
    state: Mutex<State>,
}

impl Keeping {
    pub fn new(state: &Path, config: &DaemonSettings, hub: Weak<Hub>, timing: Timing) -> Self {
        let store = Store::in_state_dir(state);
        let wanted = Wanted::of(config);
        let writer_config = Config {
            interval: timing.write_interval,
            exit_grace: timing.exit_grace,
            lines: wanted.lines,
            keep_output: wanted.keep_output,
        };
        let report = move |why: Option<&str>| {
            if let Some(hub) = hub.upgrade() {
                hub.keeping().state.lock().unwrap().failing = why.map(str::to_string);
                hub.publish_history();
            }
        };
        let writer = match Writer::start(store.clone(), writer_config, report) {
            Ok(writer) => Some(writer),
            Err(error) => {
                tracing::warn!("restore: no writer, sessions are not kept on disk: {error}");
                None
            }
        };
        Self { store, writer: Mutex::new(writer), state: Mutex::new(State { wanted, failing: None }) }
    }

    fn with_writer(&self, then: impl FnOnce(&Writer)) {
        if let Some(writer) = &*self.writer.lock().unwrap() {
            then(writer);
        }
    }

    pub fn restoring(&self) -> bool {
        self.state.lock().unwrap().wanted.restore
    }

    // ------------------------------------------------------------ the start

    /// What is on disk, read before anything is written: the records, and
    /// the output still sealed. With `sessions.restore: false` what an
    /// earlier daemon wrote goes instead, and nothing is read.
    pub fn scan(&self) -> Vec<OnDisk> {
        if !self.restoring() {
            self.with_writer(Writer::delete_all);
            return Vec::new();
        }
        self.store.scan()
    }

    /// The key to open what is on disk with, read or made by the writer;
    /// `None` while output is not kept, when the key file does not read,
    /// or when nothing on disk is sealed — a start with nothing to open
    /// makes no key (DM12b). Asked only by a start that brings sessions
    /// back: a daemon started only to stop makes none either.
    pub fn start(&self, on_disk: &[OnDisk]) -> Option<Key> {
        if !on_disk.iter().any(OnDisk::has_output) {
            return None;
        }
        let mut key = None;
        self.with_writer(|writer| key = writer.key());
        key
    }

    /// The sessions found on disk, their output opened with `key`.
    pub fn open(&self, on_disk: OnDisk, key: Option<&Key>) -> Saved {
        self.store.open(on_disk, key)
    }

    // ------------------------------------------------------------ sessions

    /// `daemon.json` read again.
    pub fn configure(&self, config: &DaemonSettings, entries: impl FnOnce() -> Vec<Arc<Entry>>) {
        let now = Wanted::of(config);
        let mut state = self.state.lock().unwrap();
        let was = std::mem::replace(&mut state.wanted, now);
        if was == now {
            return;
        }
        self.with_writer(|writer| writer.set_output(now.keep_output, now.lines));
        if was.restore && !now.restore {
            // Nothing written from now on, and what was written goes.
            self.with_writer(Writer::delete_all);
            for entry in entries() {
                entry.set_keeper(None);
            }
        } else if !was.restore && now.restore {
            // Every live session, written whole from now on (DM12e).
            for entry in entries() {
                self.add_kept(&entry);
            }
        }
    }

    /// A session to keep on disk from now on: written at once, its screen
    /// with it, then on every mark.
    pub fn add(&self, entry: &Arc<Entry>) {
        let state = self.state.lock().unwrap();
        if state.wanted.restore {
            self.add_kept(entry);
        }
    }

    /// Under the state's lock, so that a `restore: false` in between is
    /// either before (nothing added) or after (added, then deleted).
    fn add_kept(&self, entry: &Arc<Entry>) {
        let mut keeper = None;
        self.with_writer(|writer| {
            keeper = Some(writer.add(entry.id.0, Arc::new(Kept::Following(Arc::downgrade(entry)))));
        });
        entry.set_keeper(keeper);
    }

    /// The person closed it: its record goes now.
    pub fn kill(&self, entry: &Entry) {
        entry.set_keeper(None);
        self.with_writer(|writer| writer.kill(entry.id.0));
    }

    /// A session that is not here any more and was not closed by the
    /// person: a program that ended while no daemon listened. Its record
    /// goes now.
    pub fn forget(&self, id: u64) {
        self.with_writer(|writer| writer.kill(id));
    }

    /// Its program ended by itself: its record goes after the grace,
    /// unless the daemon begins to stop first — and then it is written as
    /// it last was, the writer holding it until then.
    pub fn exited(&self, entry: &Arc<Entry>) {
        entry.set_keeper(None);
        self.with_writer(|writer| writer.exited(entry.id.0, Arc::new(Kept::Held(entry.clone()))));
    }

    /// The daemon begins to stop — Shut down daemon, `molf --stop`, a
    /// `SIGTERM`: programs end now because everything does, and their
    /// records stay.
    pub fn stopping(&self) {
        self.with_writer(Writer::stopping);
    }

    /// What is marked, written now, waiting at most `FLUSH_WAIT`.
    pub fn flush(&self) {
        let mut done = true;
        self.with_writer(|writer| done = writer.flush(FLUSH_WAIT));
        if !done {
            tracing::warn!("restore: the last output was not all written in {FLUSH_WAIT:?}");
        }
    }

    /// A `SIGTERM` is about to end the worker — a logout, a shutdown: the
    /// programs end by the same signal, so their records stay, and what is
    /// marked is written while there is time (DM12c).
    pub fn before_dying(&self) {
        self.stopping();
        self.flush();
    }

    /// The last writes, and the thread ended.
    pub fn close(&self) {
        self.flush();
        if let Some(writer) = self.writer.lock().unwrap().take() {
            writer.close();
        }
    }

    /// What the person is told of output history now (D330).
    pub fn conditions(&self) -> Vec<Condition> {
        let state = self.state.lock().unwrap();
        conditions(state.wanted, state.failing.as_deref())
    }
}

/// The one mapping from what is so to what the person is told (D330): a
/// write that fails — a full disk, no permission, a key file that does not
/// read — is "attention" until one passes; with restore off nothing is.
pub fn conditions(wanted: Wanted, failing: Option<&str>) -> Vec<Condition> {
    match failing {
        Some(why) if wanted.restore => vec![Condition {
            kind: ConditionKind::HistoryNotWritten { detail: why.to_string() },
            need: Kind::Action,
            about: Some(About { key: vec!["sessions".into(), "restore".into()], place: None }),
            remedies: vec![Remedy::ShowSetting],
        }],
        _ => Vec::new(),
    }
}

/// A session as the writer reads it: followed weakly while it lives — a
/// session that is gone must not be kept alive by the thread that writes it
/// — and held, once its program exited, for the grace in which a stop may
/// still want it written.
enum Kept {
    Following(Weak<Entry>),
    Held(Arc<Entry>),
}

impl Kept {
    fn entry(&self) -> Option<Arc<Entry>> {
        match self {
            Kept::Following(entry) => entry.upgrade(),
            Kept::Held(entry) => Some(entry.clone()),
        }
    }
}

impl molf_restore::Session for Kept {
    fn record(&self) -> Option<Record> {
        let entry = self.entry()?;
        let meta = entry.meta.lock().unwrap();
        Some(Record {
            name: meta.user_name.clone(),
            order: entry.order,
            cwd: Some(meta.cwd.cwd().to_path_buf()),
            cols: meta.cols,
            rows: meta.rows,
            ..Record::new(entry.id.0)
        })
    }

    fn capture(&self, lines: u64) -> Option<Captured> {
        let live = self.entry()?.live()?;
        let (capture, kinds) = live.capture_output(lines)?;
        // A mark whose output could not be read has no time; on disk it is
        // 0, which no write ever has.
        let mark_times = kinds
            .into_iter()
            .map(|kind| match kind {
                MarkKind::Restored { written } => written.unwrap_or(0),
            })
            .collect();
        Some(Captured { capture, mark_times })
    }
}

/// What the engine is shown before a restored session's shell: the history
/// with the marks earlier restores left on their lines, a full-screen
/// program's last frame, then three blank lines with `Restored` on the
/// middle one (DM12d).
pub fn prelude(saved: &Saved) -> Vec<molf_session::Prelude> {
    use molf_restore::OutputState;
    use molf_session::Prelude;

    let mut pieces = Vec::new();
    let written = match &saved.output {
        OutputState::Read(output) => {
            let mut marks = output.marks.clone();
            marks.sort_by_key(|mark| mark.line);
            let mut from = 0usize;
            let history = &output.history;
            for mark in marks {
                let Some(at) = line_start(history, mark.line) else { continue };
                if at > from {
                    pieces.push(Prelude::Text(history[from..at].to_vec()));
                }
                from = at.max(from);
                pieces.push(Prelude::Mark(MarkKind::Restored { written: (mark.time != 0).then_some(mark.time) }));
            }
            let mut rest = history[from..].to_vec();
            if !history.is_empty() && !history.ends_with(b"\n") {
                rest.extend_from_slice(b"\r\n");
            }
            if let Some(frame) = &output.frame {
                rest.extend_from_slice(frame);
                if !frame.ends_with(b"\n") {
                    rest.extend_from_slice(b"\r\n");
                }
            }
            if !rest.is_empty() {
                pieces.push(Prelude::Text(rest));
            }
            Some(saved.record.written)
        }
        // Nothing was ever written but the record: a session that printed
        // nothing comes back with nothing, and the time it was kept.
        OutputState::None => Some(saved.record.written),
        // There was output, and it is not here: no key, or not ours.
        OutputState::Kept | OutputState::Discarded => None,
    };
    pieces.push(Prelude::Text(b"\r\n".to_vec()));
    pieces.push(Prelude::Mark(MarkKind::Restored { written }));
    pieces.push(Prelude::Text(b"\r\n\r\n".to_vec()));
    pieces
}

/// Where line `line` (from zero) of `history` begins: after the
/// `line`-th line end. `None` past the end.
fn line_start(history: &[u8], line: u32) -> Option<usize> {
    if line == 0 {
        return Some(0);
    }
    history.iter().enumerate().filter(|(_, byte)| **byte == b'\n').nth(line as usize - 1).map(|(at, _)| at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a restored session's engine shows, through the real
    /// `Session::spawn`: the history with an earlier restore's mark on its
    /// line, a full-screen program's frame under it, then the new mark on
    /// the middle of three blank rows, and the program's first output
    /// under them — which never saw any of it.
    #[cfg(unix)]
    #[test]
    fn a_restored_session_shows_history_frame_and_marks_on_their_rows() {
        use molf_restore::{Mark, Output, OutputState};
        use molf_session::{HoldPlace, Launch, PtyId, Session};

        let dir = tempfile::Builder::new().prefix("molf-p").tempdir_in("/tmp").unwrap();
        let hold = HoldPlace { exe: molf_hold::built_for_tests(), dir: dir.path().join("h"), log: None, conpty: None };
        let mut launch = Launch::shell(dir.path(), hold);
        launch.program = "/bin/sh".into();
        launch.args = vec!["-c".into(), "printf shell-here; exec sleep 30".into()];
        launch.cols = 40;
        let output = Output {
            history: b"one\r\ntwo\r\nthree".to_vec(),
            frame: Some(b"vim frame".to_vec()),
            marks: vec![Mark { line: 1, time: 5 }],
        };
        let saved =
            Saved { record: Record { written: 1_793_000_000, ..Record::new(1) }, output: OutputState::Read(output) };
        launch.prelude = prelude(&saved);
        let session = Session::spawn(PtyId(1), launch, Arc::new(|_: PtyId, _: molf_session::Event| {})).unwrap();
        let text = |session: &Session| -> Vec<String> {
            session
                .frame()
                .rows
                .iter()
                .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>().trim_end().to_string())
                .collect()
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !text(&session).iter().any(|row| row == "shell-here") {
            assert!(std::time::Instant::now() < deadline, "{:?}", text(&session));
            std::thread::sleep(Duration::from_millis(20));
        }
        let rows = text(&session);
        assert_eq!(rows[..8], ["one", "two", "three", "vim frame", "", "", "", "shell-here"]);
        assert_eq!(
            session.frame_snapshot(0).marks,
            [(1, MarkKind::Restored { written: Some(5) }), (5, MarkKind::Restored { written: Some(1_793_000_000) })]
        );
        session.kill();
    }

    /// Output that was on disk and could not be opened — no key, another
    /// key — comes back as a mark without a time; a session that never
    /// printed, with the time it was kept.
    #[test]
    fn output_that_could_not_be_read_is_a_mark_without_a_time() {
        use molf_restore::OutputState;
        use molf_session::Prelude;
        let marks = |output| {
            let saved = Saved { record: Record { written: 1_793_000_000, ..Record::new(1) }, output };
            prelude(&saved)
                .into_iter()
                .filter_map(|piece| match piece {
                    Prelude::Mark(kind) => Some(kind),
                    Prelude::Text(_) => None,
                })
                .collect::<Vec<_>>()
        };
        for state in [OutputState::Kept, OutputState::Discarded] {
            assert_eq!(marks(state), [MarkKind::Restored { written: None }]);
        }
        assert_eq!(marks(OutputState::None), [MarkKind::Restored { written: Some(1_793_000_000) }]);
    }

    /// A failing write is "attention" about Restore sessions until one
    /// passes; with restore off nothing is said.
    #[test]
    fn a_failing_write_is_said_while_restore_is_on() {
        let on = Wanted { restore: true, keep_output: true, lines: 2_000 };
        assert!(conditions(on, None).is_empty());
        let failing = conditions(on, Some("No space left on device"));
        assert_eq!(failing.len(), 1);
        assert_eq!(failing[0].kind, ConditionKind::HistoryNotWritten { detail: "No space left on device".into() });
        assert_eq!((failing[0].need, &failing[0].remedies[..]), (Kind::Action, &[Remedy::ShowSetting][..]));
        assert_eq!(failing[0].about.as_ref().unwrap().key, ["sessions", "restore"]);
        assert!(conditions(Wanted { restore: false, ..on }, Some("full")).is_empty());
    }
}
