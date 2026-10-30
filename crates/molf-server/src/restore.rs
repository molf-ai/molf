//! The daemon's side of sessions on disk (plan restore.md, D327–D336): the
//! writer every session is handed to, the key from the keyring and what its
//! state means for the person — the `History*` conditions (D330).
//!
//! `molf-restore` knows how to write and read; this decides when. A session
//! is handed to the writer when it appears (started, taken over, brought
//! back), and the hub marks it on output and on every change of what it
//! comes back with. What deletes a record is the person closing the session
//! (`Kill`) and its program ending by itself; nothing else — a holder hung
//! up during adoption (DM18 items 5 and 6) or a tab hidden while its program
//! runs (S3a) leaves it as it is.

use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use molf_proto::{About, Condition, ConditionKind, ConfigFile, Level, Remedy, SetLabel};
use molf_restore::{
    Availability, Captured, Config, Key, KeyState, KeyStore, Record, Saved, Store, Writer, keys::START_TIMEOUT,
};
use molf_session::MarkKind;
use molf_settings::DaemonSettings;

use crate::{entry::Entry, hub::Hub};

/// How long a stop or a `SIGTERM` waits for the marked sessions to be
/// written: what a shutdown leaves of the last five seconds.
pub const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// What the keyring said last, without the key.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    /// Not asked: history is off, or nobody knows where a keyring would be
    /// (a daemon inside a test).
    NotAsked,
    Ready,
    Locked,
    NoStore,
    Silent,
    Failed(String),
}

/// The three settings, as last applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Wanted {
    restore: bool,
    keep_output: bool,
    lines: u64,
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

pub struct Keeping {
    store: Store,
    writer: Mutex<Option<Writer>>,
    keys: Option<Arc<dyn KeyStore>>,
    wanted: Mutex<Wanted>,
    answer: Mutex<Answer>,
    /// Why the last write failed, until one passes.
    failing: Mutex<Option<String>>,
    /// A look at the keyring is under way; `again` asks for one more after.
    asking: AtomicBool,
    again: AtomicBool,
    /// The daemon's start asked the keyring: from then on a reread or a
    /// signal asks it again. Before, the start's own question is the one.
    started: AtomicBool,
}

impl Keeping {
    /// `keys` is `None` for a daemon that has no keyring to ask: records are
    /// written, output is not, and no condition is said.
    pub fn new(
        state: &std::path::Path,
        config: &DaemonSettings,
        keys: Option<Arc<dyn KeyStore>>,
        hub: Weak<Hub>,
    ) -> Self {
        let store = Store::in_state_dir(state);
        let wanted = Wanted::of(config);
        let writer_config = Config { lines: wanted.lines, keep_output: wanted.keep_output, ..Config::default() };
        let report = move |why: Option<&str>| {
            if let Some(hub) = hub.upgrade() {
                *hub.keeping().failing.lock().unwrap() = why.map(str::to_string);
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
        Self {
            store,
            writer: Mutex::new(writer),
            keys,
            wanted: Mutex::new(wanted),
            answer: Mutex::new(Answer::NotAsked),
            failing: Mutex::new(None),
            asking: AtomicBool::new(false),
            again: AtomicBool::new(false),
            started: AtomicBool::new(false),
        }
    }

    fn with_writer(&self, then: impl FnOnce(&Writer)) {
        if let Some(writer) = &*self.writer.lock().unwrap() {
            then(writer);
        }
    }

    pub fn restoring(&self) -> bool {
        self.wanted.lock().unwrap().restore
    }

    /// The ids on disk, for new sessions to keep away from.
    pub fn ids(&self) -> Vec<u64> {
        self.store.ids()
    }

    /// The daemon's start: the keyring asked once, waiting at most
    /// `START_TIMEOUT` (restore.md, step 5); the key comes back to read
    /// what is on disk with.
    pub fn start(&self) -> Option<Key> {
        self.started.store(true, Ordering::Release);
        self.forget_if_off();
        self.obtain()
    }

    /// `sessions.restore: false` at the start: what an earlier daemon wrote
    /// goes (restore.md, step 7).
    fn forget_if_off(&self) {
        if !self.restoring() {
            self.with_writer(Writer::delete_all);
        }
    }

    /// The start of a daemon that will not read what is on disk — one
    /// started only to stop: the keyring is asked on the side.
    pub fn start_aside(&self, hub: &Arc<Hub>) {
        self.started.store(true, Ordering::Release);
        self.forget_if_off();
        self.refresh(hub);
    }

    /// Asks the keyring, and hands the writer the key.
    fn obtain(&self) -> Option<Key> {
        let wanted = *self.wanted.lock().unwrap();
        let Some(keys) = self.keys.clone().filter(|_| wanted.history()) else {
            *self.answer.lock().unwrap() = Answer::NotAsked;
            return None;
        };
        let state = molf_restore::keys::obtain(keys, START_TIMEOUT);
        let (answer, key) = answer_of(state);
        *self.answer.lock().unwrap() = answer;
        self.with_writer(|writer| writer.set_key(key.clone()));
        key
    }

    /// The sessions on disk, their output opened with `key`.
    pub fn load(&self, key: Option<&Key>) -> Vec<Saved> {
        self.store.load(key)
    }

    /// The keyring's changes from now on ask it again.
    pub fn watch(&self, hub: &Arc<Hub>) {
        let Some(keys) = &self.keys else { return };
        let hub = Arc::downgrade(hub);
        let watching = keys.watch(Box::new(move || {
            if let Some(hub) = hub.upgrade() {
                hub.keeping().refresh(&hub);
            }
        }));
        if !watching {
            tracing::debug!("restore: the keyring's changes are not watched; asked again on a reread and an unlock");
        }
    }

    /// The keyring asked again, on a thread of its own: after a reread of
    /// `daemon.json`, a change the keyring signalled, an Unlock. Asks that
    /// come while one is under way make one more after it, not one each.
    pub fn refresh(&self, hub: &Arc<Hub>) {
        if !self.started.load(Ordering::Acquire) {
            return;
        }
        if self.asking.swap(true, Ordering::AcqRel) {
            self.again.store(true, Ordering::Release);
            return;
        }
        let hub = Arc::downgrade(hub);
        let started = std::thread::Builder::new().name("keyring-ask".into()).spawn(move || {
            loop {
                let Some(hub) = hub.upgrade() else { return };
                let keeping = hub.keeping();
                keeping.again.store(false, Ordering::Release);
                keeping.obtain();
                hub.publish_history();
                if keeping.again.load(Ordering::Acquire) {
                    continue;
                }
                keeping.asking.store(false, Ordering::Release);
                // An ask that came between the look above and the release
                // found the flag still up and only left `again`: it is
                // taken here, unless another thread took it first.
                if keeping.again.load(Ordering::Acquire) && !keeping.asking.swap(true, Ordering::AcqRel) {
                    continue;
                }
                return;
            }
        });
        if let Err(error) = started {
            self.asking.store(false, Ordering::Release);
            tracing::warn!("restore: the keyring is not asked: {error}");
        }
    }

    /// The person's word: the system's password window for the keyring,
    /// waited for on a thread of its own — it waits for a person. `done`
    /// hears how it ended.
    pub fn unlock(&self, hub: &Arc<Hub>, done: impl FnOnce(Result<(), String>) + Send + 'static) {
        let Some(keys) = self.keys.clone() else {
            return done(Err("this daemon keeps no key".into()));
        };
        let hub = Arc::downgrade(hub);
        let started = std::thread::Builder::new().name("keyring-unlock".into()).spawn(move || {
            let result = keys.unlock();
            if let Err(error) = &result {
                tracing::info!("restore: the keyring was not unlocked: {error}");
            }
            if let Some(hub) = hub.upgrade() {
                hub.keeping().refresh(&hub);
            }
            done(result);
        });
        if let Err(error) = started {
            tracing::warn!("restore: the keyring is not unlocked: {error}");
        }
    }

    /// `daemon.json` read again. Whether the keyring is to be asked again:
    /// history was turned on, or the settings are worth a fresh look.
    pub fn configure(&self, config: &DaemonSettings, entries: impl FnOnce() -> Vec<Arc<Entry>>) -> bool {
        let now = Wanted::of(config);
        let was = std::mem::replace(&mut *self.wanted.lock().unwrap(), now);
        if was == now {
            return false;
        }
        self.with_writer(|writer| writer.set_output(now.keep_output, now.lines));
        if was.restore && !now.restore {
            // Nothing written from now on, and what was written goes.
            self.with_writer(Writer::delete_all);
            for entry in entries() {
                entry.set_keeper(None);
            }
        } else if !was.restore && now.restore {
            for entry in entries() {
                self.add(&entry);
            }
        }
        was.history() != now.history()
    }

    /// A session to keep on disk from now on: written at once, then on
    /// every mark.
    pub fn add(&self, entry: &Arc<Entry>) {
        if !self.restoring() {
            return;
        }
        let mut keeper = None;
        self.with_writer(|writer| {
            keeper = Some(writer.add(entry.id.0, Arc::new(Kept(Arc::downgrade(entry)))));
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
    /// unless the daemon begins to stop first.
    pub fn exited(&self, entry: &Entry) {
        entry.set_keeper(None);
        self.with_writer(|writer| writer.exited(entry.id.0));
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
        let wanted = *self.wanted.lock().unwrap();
        if !wanted.restore {
            return Vec::new();
        }
        let mut conditions = Vec::new();
        if let Some(why) = &*self.failing.lock().unwrap() {
            conditions.push(Condition {
                kind: ConditionKind::HistoryNotWritten { detail: why.clone() },
                level: Level::Attention,
                about: Some(about(&["sessions", "restore"])),
                remedies: vec![Remedy::ShowSetting],
            });
        }
        if !wanted.keep_output {
            return conditions;
        }
        let availability = match &*self.answer.lock().unwrap() {
            Answer::NotAsked | Answer::Ready => return conditions,
            Answer::Locked => Availability::Locked,
            Answer::NoStore if desktop => Availability::NoKeyring,
            Answer::NoStore => Availability::NoDesktop,
            Answer::Silent => Availability::Failed("the keyring did not answer".into()),
            Answer::Failed(detail) => Availability::Failed(detail.clone()),
        };
        conditions.extend(condition(availability));
        conditions
    }
}

/// The key's state as an answer to keep and a key to use.
fn answer_of(state: KeyState) -> (Answer, Option<Key>) {
    match state {
        KeyState::Ready { key, .. } => (Answer::Ready, Some(key)),
        KeyState::Locked => (Answer::Locked, None),
        KeyState::NoStore { detail } => {
            tracing::debug!("restore: no keyring: {detail}");
            (Answer::NoStore, None)
        }
        KeyState::Silent => (Answer::Silent, None),
        KeyState::Failed { detail } => {
            tracing::warn!("restore: the keyring failed: {detail}");
            (Answer::Failed(detail), None)
        }
    }
}

fn about(key: &[&str]) -> About {
    About { file: ConfigFile::Daemon, key: key.iter().map(|part| part.to_string()).collect(), place: None }
}

/// Keep recent output — the setting every one of them is about.
const KEEP_OUTPUT: &[&str] = &["sessions", "keep_output"];

/// D330: "attention" with what can be done on a desktop, a quiet fact
/// beside the setting on a host without one.
fn condition(availability: Availability) -> Option<Condition> {
    let turn_off = Remedy::Set {
        key: KEEP_OUTPUT.iter().map(|part| part.to_string()).collect(),
        value: Some(serde_json::Value::Bool(false)),
        label: SetLabel::TurnOff,
    };
    let (kind, level, remedies) = match availability {
        Availability::Ready => return None,
        Availability::NoDesktop => (ConditionKind::HistoryNoKeyring, Level::Info, Vec::new()),
        Availability::NoKeyring => {
            (ConditionKind::HistoryNoKeyring, Level::Attention, vec![Remedy::ShowSetting, turn_off])
        }
        Availability::Locked => (
            ConditionKind::HistoryKeyringLocked,
            Level::Attention,
            vec![Remedy::Command { id: "daemon::UnlockKeyring".into(), args: None }, Remedy::ShowSetting, turn_off],
        ),
        Availability::Failed(detail) => {
            (ConditionKind::HistoryKeyringFailed { detail }, Level::Attention, vec![Remedy::ShowSetting, turn_off])
        }
    };
    Some(Condition { kind, level, about: Some(about(KEEP_OUTPUT)), remedies })
}

/// A session as the writer reads it. Holds the entry weakly: a session that
/// is gone must not be kept alive by the thread that writes it.
struct Kept(Weak<Entry>);

impl molf_restore::Session for Kept {
    fn record(&self) -> Record {
        let Some(entry) = self.0.upgrade() else { return Record::new(0) };
        let meta = entry.meta.lock().unwrap();
        Record {
            name: meta.user_name.clone(),
            order: entry.order,
            cwd: Some(meta.cwd.cwd().to_path_buf()),
            cols: meta.cols,
            rows: meta.rows,
            ..Record::new(entry.id.0)
        }
    }

    /// Only `capture_output` under the terminal's lock (restore.md, step 2).
    fn capture(&self, lines: u64) -> Option<Captured> {
        let live = self.0.upgrade()?.live()?;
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

/// What the engine is shown before a restored session's shell: the history,
/// a full-screen program's last frame, three blank lines with `Restored` on
/// the middle one, and the marks earlier restores left, on their lines
/// (restore.md, step 5).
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
    use molf_restore::{Mark, Output, OutputState};
    use molf_session::Prelude;

    use super::*;

    fn saved(output: OutputState) -> Saved {
        Saved { record: Record { written: 1_793_000_000, ..Record::new(1) }, output }
    }

    fn texts_and_marks(pieces: &[Prelude]) -> Vec<String> {
        pieces
            .iter()
            .map(|piece| match piece {
                Prelude::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                Prelude::Mark(MarkKind::Restored { written }) => format!("<{written:?}>"),
            })
            .collect()
    }

    #[test]
    fn the_history_then_the_frame_then_a_blank_a_mark_and_two_blanks() {
        let output = Output {
            history: b"one\r\ntwo\r\nthree".to_vec(),
            frame: Some(b"vim frame\x1b[0m".to_vec()),
            marks: vec![Mark { line: 1, time: 5 }],
        };
        let pieces = prelude(&saved(OutputState::Read(output)));
        assert_eq!(
            texts_and_marks(&pieces),
            ["one\r\n", "<Some(5)>", "two\r\nthree\r\nvim frame\x1b[0m\r\n", "\r\n", "<Some(1793000000)>", "\r\n\r\n",]
        );
    }

    #[test]
    fn output_that_could_not_be_read_has_a_mark_without_a_time() {
        for state in [OutputState::Kept, OutputState::Discarded] {
            assert_eq!(texts_and_marks(&prelude(&saved(state))), ["\r\n", "<None>", "\r\n\r\n"]);
        }
        assert_eq!(texts_and_marks(&prelude(&saved(OutputState::None))), ["\r\n", "<Some(1793000000)>", "\r\n\r\n"]);
    }

    #[test]
    fn a_mark_on_disk_without_a_time_comes_back_without_one() {
        let output = Output { history: b"a\r\nb\r\n".to_vec(), frame: None, marks: vec![Mark { line: 0, time: 0 }] };
        let pieces = prelude(&saved(OutputState::Read(output)));
        assert_eq!(texts_and_marks(&pieces)[..2], ["<None>", "a\r\nb\r\n"]);
    }

    #[test]
    fn a_restored_engine_has_the_marks_on_their_rows() {
        let output = Output {
            history: (0..30).map(|n| format!("line {n}\r\n")).collect::<String>().into_bytes(),
            frame: None,
            marks: vec![Mark { line: 10, time: 7 }],
        };
        let mut term = ghostty_vt::Term::new(40, 8, 1_000);
        let mut marks = Vec::new();
        for piece in prelude(&saved(OutputState::Read(output))) {
            match piece {
                Prelude::Text(bytes) => term.feed(&bytes),
                Prelude::Mark(kind) => marks.push((term.cursor_row().unwrap(), kind)),
            }
        }
        let text =
            |row: u64| term.read_text(ghostty_vt::Pos { row, col: 0 }, ghostty_vt::Pos { row, col: 39 }).unwrap();
        assert_eq!(marks[0].0, 10);
        assert_eq!(text(10).trim(), "line 10");
        // 30 lines, a blank, the mark, a blank: the shell starts on 33.
        assert_eq!(marks[1].0, 31);
        assert!(text(31).trim().is_empty());
        assert_eq!(term.cursor_row(), Some(33));
    }

    fn condition_of(answer: Answer, desktop: bool) -> Vec<(ConditionKind, Level, usize)> {
        let keeping = Keeping {
            store: Store::at("/nonexistent".into()),
            writer: Mutex::new(None),
            keys: None,
            wanted: Mutex::new(Wanted { restore: true, keep_output: true, lines: 2_000 }),
            answer: Mutex::new(answer),
            failing: Mutex::new(None),
            asking: AtomicBool::new(false),
            again: AtomicBool::new(false),
            started: AtomicBool::new(true),
        };
        keeping.conditions(desktop).into_iter().map(|c| (c.kind, c.level, c.remedies.len())).collect()
    }

    #[test]
    fn what_the_keyring_said_is_attention_on_a_desktop_and_a_fact_without_one() {
        assert_eq!(condition_of(Answer::Ready, true), []);
        assert_eq!(condition_of(Answer::NotAsked, true), []);
        assert_eq!(condition_of(Answer::NoStore, true), [(ConditionKind::HistoryNoKeyring, Level::Attention, 2)]);
        assert_eq!(condition_of(Answer::NoStore, false), [(ConditionKind::HistoryNoKeyring, Level::Info, 0)]);
        assert_eq!(condition_of(Answer::Locked, false), [(ConditionKind::HistoryKeyringLocked, Level::Attention, 3)]);
        assert!(matches!(
            &condition_of(Answer::Silent, true)[..],
            [(ConditionKind::HistoryKeyringFailed { .. }, Level::Attention, 2)]
        ));
    }
}
