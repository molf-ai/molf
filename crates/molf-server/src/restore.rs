//! The daemon's side of sessions on disk (D327–D336, spec/daemon.md
//! DM12–DM12e): the writer every session is handed to, the keyring the key
//! comes from, and what their state means for the person — the `History*`
//! conditions (D330).
//!
//! `molf-restore` knows how to write, read and ask; this decides when. A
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

use molf_proto::{About, Condition, ConditionKind, Level, Remedy, SetLabel};
use molf_restore::{
    Captured, Config, Failure, KeyState, KeyStore, Keyring, Keys, OnDisk, Record, Saved, Store, UnlockError, Writer,
};
use molf_session::MarkKind;
use molf_settings::DaemonSettings;

use crate::{entry::Entry, hub::Hub, timing::Timing};

/// How long a stop or a `SIGTERM` waits for the marked sessions to be
/// written: what a shutdown leaves of the last five seconds.
pub const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// What the keyring said last, without the key: what the conditions are
/// made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// Not asked: output is not kept, or there is no keyring to ask (a
    /// daemon inside a test that keeps none).
    NotAsked,
    /// Asked, and no answer yet — for less than the start waits.
    Waiting,
    /// Asked, and no answer for longer than that.
    Silent,
    Ready,
    Locked,
    NoCollection,
    NoStore,
    Failed(Failure),
}

impl Heard {
    fn of(state: &KeyState) -> Self {
        match state {
            KeyState::Ready { .. } => Heard::Ready,
            KeyState::Locked => Heard::Locked,
            KeyState::NoCollection => Heard::NoCollection,
            KeyState::NoStore => Heard::NoStore,
            KeyState::Failed(failure) => Heard::Failed(failure.clone()),
        }
    }
}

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

    /// Whether output is written, and so whether a key is wanted.
    fn history(self) -> bool {
        self.restore && self.keep_output
    }
}

/// Under one lock: whether a session is kept is decided against the
/// settings it was decided under, so a session started while `restore` is
/// turned off can never slip onto the disk after the rest was deleted.
struct State {
    wanted: Wanted,
    heard: Heard,
    /// Why the last write failed, until one passes.
    failing: Option<String>,
    /// This start brought sessions back without a key to their output.
    /// With no keyring at all that is history lost, said once (D337).
    bare: bool,
    /// The person dismissed that for good (`DISMISSED`).
    dismissed: bool,
}

/// Beside the sessions in the state directory: the person dismissed
/// "sessions came back without their output, there is no keyring" — a
/// file, as the one answer molf keeps of a person's in this directory.
const DISMISSED: &str = "history-no-keyring-dismissed";

pub struct Keeping {
    store: Store,
    writer: Mutex<Option<Writer>>,
    /// `None` for a daemon that has no keyring to ask: records are written,
    /// output is not, and no condition is said.
    keyring: Option<Arc<Keyring>>,
    state: Mutex<State>,
    /// How long the start waits for the keyring, and the writer's times.
    timing: Timing,
    hub: Weak<Hub>,
    /// [`start`](Self::start) has run: from then on the keyring is asked.
    started: std::sync::atomic::AtomicBool,
    /// The keyring's first answer, if "locked", is followed by its password
    /// window (`unlock_when_locked`); taken by whichever comes first, that
    /// answer or the arming.
    unlock_armed: std::sync::atomic::AtomicBool,
    dismissed_file: std::path::PathBuf,
}

impl Keeping {
    pub fn new(
        state: &Path,
        config: &DaemonSettings,
        keys: Option<Arc<dyn KeyStore>>,
        hub: Weak<Hub>,
        timing: Timing,
    ) -> Self {
        let store = Store::in_state_dir(state);
        let wanted = Wanted::of(config);
        let writer_config = Config {
            interval: timing.write_interval,
            exit_grace: timing.exit_grace,
            lines: wanted.lines,
            keep_output: wanted.keep_output,
        };
        let reporting = hub.clone();
        let report = move |why: Option<&str>| {
            if let Some(hub) = reporting.upgrade() {
                hub.keeping().state.lock().unwrap().failing = why.map(str::to_string);
                hub.publish_history();
            }
        };
        let writer = match Writer::start(store.clone(), None, writer_config, report) {
            Ok(writer) => Some(writer),
            Err(error) => {
                tracing::warn!("restore: no writer, sessions are not kept on disk: {error}");
                None
            }
        };
        let hearing = hub.clone();
        let keyring = keys.and_then(|keys| {
            let heard = move |state: &KeyState| {
                if let Some(hub) = hearing.upgrade() {
                    hub.keeping().heard(state);
                    hub.publish_history();
                }
            };
            match Keyring::start(keys, heard) {
                Ok(keyring) => Some(Arc::new(keyring)),
                Err(error) => {
                    tracing::warn!("restore: the keyring cannot be asked: {error}");
                    None
                }
            }
        });
        Self {
            store,
            writer: Mutex::new(writer),
            keyring,
            state: Mutex::new(State {
                wanted,
                heard: Heard::NotAsked,
                failing: None,
                bare: false,
                dismissed: state.join(DISMISSED).exists(),
            }),
            timing,
            hub,
            started: std::sync::atomic::AtomicBool::new(false),
            unlock_armed: std::sync::atomic::AtomicBool::new(false),
            dismissed_file: state.join(DISMISSED),
        }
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

    /// The daemon's start asks the keyring, without waiting: the answer is
    /// waited for only where there is output to open
    /// ([`keys_for`](Self::keys_for)), and taken whenever it comes. Before
    /// this nothing asks — `daemon.json` read during the assembly included:
    /// a daemon started only to stop never asks at all.
    pub fn start(&self) {
        self.started.store(true, std::sync::atomic::Ordering::Release);
        self.ask();
        if let Some(keyring) = &self.keyring
            && !keyring.watch()
        {
            tracing::debug!("restore: the keyring's changes are not watched; asked again on a reread and an unlock");
        }
    }

    /// The keys to open `on_disk` with: waited for, at most what is left of
    /// the start's wait, only when some of it has output to open — a daemon
    /// with nothing sealed on disk starts without the keyring's answer.
    pub fn keys_for(&self, on_disk: &[OnDisk], left: Duration) -> Option<Keys> {
        if !on_disk.iter().any(OnDisk::has_output) || !self.state.lock().unwrap().wanted.history() {
            return None;
        }
        self.keyring.as_ref()?.wait(left)?.keys().cloned()
    }

    /// The keyring said it is locked, and `on_disk` has output it would
    /// open: worth the system's password window at the start (DM12b).
    pub fn locked_over(&self, on_disk: &[OnDisk]) -> bool {
        on_disk.iter().any(OnDisk::has_output)
            && self.state.lock().unwrap().wanted.history()
            && self.keyring.as_ref().and_then(|keyring| keyring.wait(Duration::ZERO)) == Some(KeyState::Locked)
    }

    /// The system's password window at the start, waited for until the
    /// person answers it — a person takes what they take, and the window
    /// says what it waits for. The wait also ends when `go_on` says the
    /// daemon is to stop or restart, when the window asks to go on without
    /// history (`skip` appears) and when output is no longer kept. The
    /// keys it opened, if it did; otherwise the sessions come back without
    /// their output, which stays on disk, as before.
    pub fn unlock_at_start(&self, skip: &Path, go_on: &mut dyn FnMut() -> bool) -> Option<Keys> {
        use std::sync::mpsc::{RecvTimeoutError, channel};
        let keyring = self.keyring.as_ref()?;
        let (done, ended) = channel();
        keyring.unlock(move |result| {
            let _ = done.send(result);
        });
        loop {
            match ended.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(())) => break,
                Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {
                    if skip.exists() {
                        tracing::info!("the window asked to go on without the sessions' output");
                        return None;
                    }
                    if !go_on() || !self.state.lock().unwrap().wanted.history() {
                        return None;
                    }
                }
            }
        }
        // The look that follows an unlock has answered by now.
        keyring.wait(Duration::ZERO)?.keys().cloned()
    }

    /// The keyring's password window if — and only if — its first answer
    /// is "locked": a start with nothing on disk to open does not wait for
    /// it, and what comes from now on is kept once it is opened (D337). No
    /// default collection, no keyring at all: nothing is shown, the setting
    /// says it.
    pub fn unlock_when_locked(&self) {
        use std::sync::atomic::Ordering;
        let Some(keyring) = &self.keyring else { return };
        self.unlock_armed.store(true, Ordering::Release);
        // Answered already: taken here, unless `heard` took it meanwhile.
        if let Some(answer) = keyring.wait(Duration::ZERO) {
            self.answered_while_armed(&answer);
        }
    }

    fn answered_while_armed(&self, answer: &KeyState) {
        if self.unlock_armed.swap(false, std::sync::atomic::Ordering::AcqRel)
            && *answer == KeyState::Locked
            && self.state.lock().unwrap().wanted.history()
        {
            tracing::info!("the keyring is locked; its password window is shown");
            self.unlock(|_| {});
        }
    }

    /// Sessions came back without a key to open their output: with no
    /// keyring at all, the person is told once (D337).
    pub fn came_back_bare(&self) {
        self.state.lock().unwrap().bare = true;
    }

    /// The person dismissed `kind` for good. Only the one condition that
    /// offers it can be.
    pub fn dismiss(&self, kind: &ConditionKind) -> bool {
        if *kind != ConditionKind::HistoryLostNoKeyring {
            return false;
        }
        if let Err(error) = std::fs::write(&self.dismissed_file, b"") {
            tracing::warn!("restore: the dismissal is not kept for the next start: {error}");
        }
        self.state.lock().unwrap().dismissed = true;
        true
    }

    /// The sessions found on disk, their output opened with `keys`.
    pub fn open(&self, on_disk: OnDisk, keys: Option<&Keys>) -> Saved {
        self.store.open(on_disk, keys)
    }

    // ------------------------------------------------------------ the keyring

    /// Look at the keyring (again), when output is kept: the start, a
    /// reread of `daemon.json`. One that has not answered within the
    /// start's wait is said to be silent until it does.
    pub fn ask(&self) {
        let Some(keyring) = &self.keyring else { return };
        if !self.started.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        {
            let mut state = self.state.lock().unwrap();
            if !state.wanted.history() {
                return;
            }
            if state.heard == Heard::NotAsked {
                state.heard = Heard::Waiting;
            }
        }
        keyring.ask();
        let Some(hub) = self.hub.upgrade() else { return };
        let later = Arc::downgrade(&hub);
        hub.after(self.timing.keyring_wait, move || {
            let Some(hub) = later.upgrade() else { return };
            let silent = {
                let mut state = hub.keeping().state.lock().unwrap();
                let silent = state.heard == Heard::Waiting;
                if silent {
                    state.heard = Heard::Silent;
                }
                silent
            };
            if silent {
                hub.publish_history();
            }
        });
    }

    /// What the keyring answered, whenever it answered: the key goes to the
    /// writer from the next mark on. An answer to a question asked while
    /// output was kept, arriving after it was turned off, is not taken.
    fn heard(&self, answer: &KeyState) {
        let mut state = self.state.lock().unwrap();
        if !state.wanted.history() {
            return;
        }
        state.heard = Heard::of(answer);
        self.with_writer(|writer| writer.set_keys(answer.keys().cloned()));
        drop(state);
        self.answered_while_armed(answer);
    }

    /// The person's word: the system's password window for the keyring,
    /// waited for on the keyring's thread — it waits for a person. `done`
    /// hears how it ended; a look at the keyring follows either way.
    pub fn unlock(&self, done: impl FnOnce(Result<(), UnlockError>) + Send + 'static) {
        match &self.keyring {
            Some(keyring) => keyring.unlock(done),
            None => done(Err(UnlockError::NoKeyring)),
        }
    }

    // ------------------------------------------------------------ sessions

    /// `daemon.json` read again. Whether output is kept now and the keyring
    /// is to be asked.
    pub fn configure(&self, config: &DaemonSettings, entries: impl FnOnce() -> Vec<Arc<Entry>>) -> bool {
        let now = Wanted::of(config);
        let mut state = self.state.lock().unwrap();
        let was = std::mem::replace(&mut state.wanted, now);
        if was != now {
            self.with_writer(|writer| writer.set_output(now.keep_output, now.lines));
            if !now.history() {
                state.heard = Heard::NotAsked;
                self.with_writer(|writer| writer.set_keys(None));
            }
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
        now.history()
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

    /// What the person is told of output history now (D330). `desktop`:
    /// whether this host has a desktop (D321, D322).
    pub fn conditions(&self, desktop: bool) -> Vec<Condition> {
        let state = self.state.lock().unwrap();
        let lost = state.bare && !state.dismissed;
        conditions(state.wanted, &state.heard, state.failing.as_deref(), desktop, lost)
    }
}

/// The one mapping from what is so to what the person is told (D330):
/// "attention" with what can be done on a desktop, a quiet fact beside the
/// setting on a host without one.
/// `lost`: sessions came back without their output at this start, and the
/// person has not dismissed being told.
pub fn conditions(wanted: Wanted, heard: &Heard, failing: Option<&str>, desktop: bool, lost: bool) -> Vec<Condition> {
    if !wanted.restore {
        return Vec::new();
    }
    let mut conditions = Vec::new();
    if let Some(why) = failing {
        conditions.push(Condition {
            kind: ConditionKind::HistoryNotWritten { detail: why.to_string() },
            level: Level::Attention,
            about: Some(about(RESTORE)),
            remedies: vec![Remedy::ShowSetting],
        });
    }
    if !wanted.keep_output {
        return conditions;
    }
    let turn_off = || Remedy::Set {
        key: KEEP_OUTPUT.iter().map(|part| part.to_string()).collect(),
        value: Some(serde_json::Value::Bool(false)),
        label: SetLabel::TurnOff,
    };
    let attention = |kind| Condition {
        kind,
        level: Level::Attention,
        about: Some(about(KEEP_OUTPUT)),
        remedies: vec![Remedy::ShowSetting, turn_off()],
    };
    if let Heard::NoStore | Heard::NoCollection = heard {
        // No keyring is no loss yet: a fact beside the setting, never a
        // prompt or "attention" for someone who just installed molf. Once
        // sessions came back without their output it is said, until
        // dismissed (D337). Making a collection asks for a new password,
        // so only where someone sits at this screen, and only by a click.
        let create = (*heard == Heard::NoCollection && desktop).then_some(Remedy::CreateKeyring);
        conditions.push(Condition {
            kind: ConditionKind::HistoryNoKeyring,
            level: Level::Info,
            about: Some(about(KEEP_OUTPUT)),
            remedies: create.iter().cloned().collect(),
        });
        if lost {
            conditions.push(Condition {
                kind: ConditionKind::HistoryLostNoKeyring,
                level: Level::Attention,
                about: Some(about(KEEP_OUTPUT)),
                remedies: create.into_iter().chain([Remedy::ShowSetting, Remedy::Dismiss]).collect(),
            });
        }
        return conditions;
    }
    conditions.extend(match heard {
        Heard::NotAsked | Heard::Waiting | Heard::Ready | Heard::NoStore | Heard::NoCollection => None,
        Heard::Locked => Some(Condition {
            kind: ConditionKind::HistoryKeyringLocked,
            level: Level::Attention,
            about: Some(about(KEEP_OUTPUT)),
            remedies: vec![Remedy::UnlockKeyring, Remedy::ShowSetting, turn_off()],
        }),
        Heard::Silent => Some(attention(ConditionKind::HistoryKeyringSilent)),
        Heard::Failed(Failure::NotAKey) => Some(attention(ConditionKind::HistoryKeyUnusable)),
        Heard::Failed(Failure::Service(detail)) => {
            Some(attention(ConditionKind::HistoryKeyringFailed { detail: detail.clone() }))
        }
    });
    conditions
}

fn about(key: &[&str]) -> About {
    About { key: key.iter().map(|part| part.to_string()).collect(), place: None }
}

/// Keep recent output — what every keyring condition is about.
const KEEP_OUTPUT: &[&str] = &["sessions", "keep_output"];
/// Restore sessions — what a failing write is about.
const RESTORE: &[&str] = &["sessions", "restore"];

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

    const ON: Wanted = Wanted { restore: true, keep_output: true, lines: 2_000 };

    fn turn_off() -> Remedy {
        Remedy::Set {
            key: vec!["sessions".into(), "keep_output".into()],
            value: Some(false.into()),
            label: SetLabel::TurnOff,
        }
    }

    fn kinds(conditions: &[Condition]) -> Vec<(ConditionKind, Level, Vec<Remedy>)> {
        conditions.iter().map(|c| (c.kind.clone(), c.level, c.remedies.clone())).collect()
    }

    /// Every state the keyring can be in, and exactly what the person is
    /// offered for it: Unlock… first where it is locked, Show setting and
    /// Turn off wherever output waits on a keyring that is there, and
    /// nothing while the answer is still within the start's wait. No
    /// keyring is only a fact beside the setting — Create keyring… there
    /// when a service has no collection and someone is at this screen —
    /// and "attention" once sessions came back without their output,
    /// until dismissed (D337).
    #[test]
    fn each_keyring_state_has_its_condition_and_its_remedies() {
        let one = |heard: Heard, desktop| kinds(&conditions(ON, &heard, None, desktop, false));
        let attention = |kind| vec![(kind, Level::Attention, vec![Remedy::ShowSetting, turn_off()])];
        let fact = |remedies| (ConditionKind::HistoryNoKeyring, Level::Info, remedies);
        assert_eq!(one(Heard::Ready, true), []);
        assert_eq!(one(Heard::NotAsked, true), []);
        assert_eq!(one(Heard::Waiting, true), [], "not yet silent");
        assert_eq!(one(Heard::NoStore, true), [fact(vec![])]);
        assert_eq!(one(Heard::NoStore, false), [fact(vec![])]);
        assert_eq!(one(Heard::NoCollection, true), [fact(vec![Remedy::CreateKeyring])]);
        assert_eq!(one(Heard::NoCollection, false), [fact(vec![])]);
        assert_eq!(
            one(Heard::Locked, false),
            [(
                ConditionKind::HistoryKeyringLocked,
                Level::Attention,
                vec![Remedy::UnlockKeyring, Remedy::ShowSetting, turn_off()]
            )]
        );
        assert_eq!(one(Heard::Silent, true), attention(ConditionKind::HistoryKeyringSilent));
        assert_eq!(one(Heard::Failed(Failure::NotAKey), true), attention(ConditionKind::HistoryKeyUnusable));
        assert_eq!(
            one(Heard::Failed(Failure::Service("org.freedesktop.Secret.Error.X".into())), true),
            attention(ConditionKind::HistoryKeyringFailed { detail: "org.freedesktop.Secret.Error.X".into() })
        );
        let about = conditions(ON, &Heard::Locked, None, true, false)[0].about.clone().unwrap();
        assert_eq!(about.key, ["sessions", "keep_output"]);

        let lost = |heard: Heard, desktop| kinds(&conditions(ON, &heard, None, desktop, true));
        assert_eq!(
            lost(Heard::NoCollection, true),
            [
                fact(vec![Remedy::CreateKeyring]),
                (
                    ConditionKind::HistoryLostNoKeyring,
                    Level::Attention,
                    vec![Remedy::CreateKeyring, Remedy::ShowSetting, Remedy::Dismiss]
                )
            ]
        );
        assert_eq!(
            lost(Heard::NoStore, false)[1],
            (ConditionKind::HistoryLostNoKeyring, Level::Attention, vec![Remedy::ShowSetting, Remedy::Dismiss])
        );
        assert_eq!(lost(Heard::Locked, true).len(), 1, "a locked keyring loses nothing for good");
    }

    /// A failing write is about Restore sessions, said beside whatever the
    /// keyring says; with output off only the write counts, and with
    /// restore off nothing at all.
    #[test]
    fn a_failing_write_and_the_settings_that_silence_the_keyring() {
        let both = conditions(ON, &Heard::Locked, Some("No space left on device"), true, false);
        assert_eq!(
            kinds(&both)[0],
            (
                ConditionKind::HistoryNotWritten { detail: "No space left on device".into() },
                Level::Attention,
                vec![Remedy::ShowSetting]
            )
        );
        assert_eq!(both[0].about.as_ref().unwrap().key, ["sessions", "restore"]);
        assert_eq!(both[1].kind, ConditionKind::HistoryKeyringLocked);

        let output_off = Wanted { keep_output: false, ..ON };
        assert_eq!(kinds(&conditions(output_off, &Heard::Locked, None, true, false)), []);
        assert_eq!(conditions(output_off, &Heard::Locked, Some("full"), true, false).len(), 1);
        let restore_off = Wanted { restore: false, ..ON };
        assert_eq!(kinds(&conditions(restore_off, &Heard::Locked, Some("full"), true, false)), []);
    }
}
