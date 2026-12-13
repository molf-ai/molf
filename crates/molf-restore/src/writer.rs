//! The one thread that writes sessions to disk and deletes them.
//!
//! A session is *marked* when it appears and when something it would come
//! back with changes — output, size, folder, name, place in the list — and
//! written at most once per interval (5 s). Output is captured when the
//! session is handed over and then only after there was output: an idle
//! session costs nothing. The capture is the only moment the session's
//! terminal is locked (`Term::capture_output`: the text of the primary
//! screen, or — under a full-screen program — its frame and a snapshot of
//! the engine); decoding, compressing, sealing and the `fsync` happen here,
//! after it is released.
//!
//! The key is the writer's too: read from `sessions/key`, or made there, on
//! this thread and nowhere else — the first output to seal makes it, and
//! turning output off deletes it with the output, so a key read elsewhere
//! can never be one this thread is about to delete.
//!
//! Deleting goes through the same thread on purpose: were it done by the
//! caller, a write already under way would rename its finished file into
//! place after the delete, and a closed session would come back.
//!
//! When a program exits by itself the record is deleted ten seconds later,
//! unless the daemon begins to stop in the meantime. A shutdown or a logout
//! ends programs the same way — the holder hangs them up, or systemd sends
//! `SIGTERM` to the whole cgroup — and the only thing that tells the two
//! apart is time: the daemon gets the same signal within the same seconds.
//! While it waits, the writer holds the exited session itself: if
//! the stop comes, what is written is the session as it last was, never a
//! record made up for a session that is gone.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ghostty_vt::Capture;

use crate::keys::Key;
use crate::record::{RECORD_VERSION, Record};
use crate::seal::{Mark, Output};
use crate::store::Store;

/// The knobs of the writer. Defaults are what a person is assumed to
/// want; tests shrink the times.
#[derive(Debug, Clone)]
pub struct Config {
    /// The least time between two writes of one session (herdr and orca
    /// use the same: longer writes less and loses more to a power cut).
    pub interval: Duration,
    /// How long a session whose program exited keeps its record, waiting
    /// to see whether the daemon is stopping.
    pub exit_grace: Duration,
    /// Lines of history kept (`sessions.keep_output_lines`).
    pub lines: u64,
    /// Whether output is written at all (`sessions.keep_output`); without
    /// it only records are, and the output already on disk is deleted.
    pub keep_output: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { interval: Duration::from_secs(5), exit_grace: Duration::from_secs(10), lines: 2_000, keep_output: true }
    }
}

/// A session as the writer sees it; the daemon implements it.
pub trait Session: Send + Sync {
    /// The open part, as it is now; `None` once the session is gone, and
    /// then nothing is written for it — what is on disk is its last true
    /// record. `id`, `version` and `written` are the writer's to fill.
    fn record(&self) -> Option<Record>;

    /// Lock the terminal, `Term::capture_output(lines, rows of the marks)`,
    /// unlock — nothing else under the lock. `None` once the terminal is
    /// gone.
    fn capture(&self, lines: u64) -> Option<Captured>;
}

/// A capture and the times of the marks whose rows it was given, in the
/// same order.
pub struct Captured {
    pub capture: Capture,
    pub mark_times: Vec<i64>,
}

const OUTPUT: u8 = 1;
const META: u8 = 2;

/// Hears "writes fail, and why" and "writes succeed again".
type Report = Box<dyn Fn(Option<&str>) + Send>;

/// Marks one session, from whatever thread notices the change. Cheap
/// enough for every read from the pty: a flag, and a message to the writer
/// only when the session was clean.
#[derive(Clone)]
pub struct Handle {
    id: u64,
    flags: Arc<AtomicU8>,
    tx: Sender<Command>,
}

impl Handle {
    /// The program wrote something.
    pub fn output(&self) {
        self.mark(OUTPUT);
    }

    /// Its size, folder, name or place in the list changed.
    pub fn changed(&self) {
        self.mark(META);
    }

    fn mark(&self, flag: u8) {
        if self.flags.fetch_or(flag, Ordering::AcqRel) == 0 {
            let _ = self.tx.send(Command::Marked(self.id));
        }
    }
}

enum Command {
    Add(u64, Arc<dyn Session>, Arc<AtomicU8>),
    Marked(u64),
    Kill(u64),
    Exited(u64, Arc<dyn Session>),
    Stopping,
    Key(SyncSender<Option<Key>>),
    Output { keep: bool, lines: u64 },
    DeleteAll,
    Flush(SyncSender<()>),
    Quit,
}

pub struct Writer {
    tx: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    /// Start the thread. `report` hears every change
    /// between "writes fail" (`Some(why)`) and "writes succeed again"
    /// (`None`), for the daemon's "attention".
    pub fn start(
        store: Store,
        config: Config,
        report: impl Fn(Option<&str>) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("restore-writer".into())
            .spawn(move || Worker::new(store, config, Box::new(report)).run(rx))?;
        Ok(Self { tx, thread: Some(thread) })
    }

    /// A session to keep on disk: written as soon as it can be — its
    /// output too, whatever it already shows: a session handed over when
    /// restore was turned on, or taken over from a holder, may print
    /// nothing for hours — and then on every mark. The same id again
    /// replaces the earlier session.
    pub fn add(&self, id: u64, session: Arc<dyn Session>) -> Handle {
        let flags = Arc::new(AtomicU8::new(OUTPUT | META));
        let _ = self.tx.send(Command::Add(id, session, flags.clone()));
        Handle { id, flags, tx: self.tx.clone() }
    }

    /// The person closed the session (`Kill`): its record goes now.
    pub fn kill(&self, id: u64) {
        let _ = self.tx.send(Command::Kill(id));
    }

    /// Its program ended by itself (`exit`, Ctrl+D, a crash): the record
    /// goes after [`Config::exit_grace`], unless [`stopping`](Self::stopping)
    /// comes first. Nothing more is written for it meanwhile. `last` is the
    /// session held from now on, strongly — the daemon lets go of it at
    /// once, and a stop within the grace writes what it last was.
    pub fn exited(&self, id: u64, last: Arc<dyn Session>) {
        let _ = self.tx.send(Command::Exited(id, last));
    }

    /// The daemon began to stop — a signal, Shut down daemon, `molf --stop`.
    /// Every pending deletion of an exited session is called off, and later
    /// exits no longer delete: those programs are ending because everything
    /// is.
    pub fn stopping(&self) {
        let _ = self.tx.send(Command::Stopping);
    }

    /// The key, read or made, for the daemon's start to open what is on
    /// disk with; `None` while output is not kept, or when the key file
    /// does not read — and then that is reported as a failing write.
    pub fn key(&self) -> Option<Key> {
        let (reply, answer) = mpsc::sync_channel(1);
        self.tx.send(Command::Key(reply)).ok()?;
        answer.recv().ok().flatten()
    }

    /// `sessions.keep_output` and `sessions.keep_output_lines` as they are
    /// now. Turned off, the output files on disk and the key are deleted
    /// with the next command — through this thread, so a write under way
    /// cannot put one back — and only records are written from then on.
    /// Turned on, every session's screen is written as it is now, over
    /// what is on disk (no rewriting the past).
    pub fn set_output(&self, keep: bool, lines: u64) {
        let _ = self.tx.send(Command::Output { keep, lines });
    }

    /// Forget every session on disk, and stop writing the ones known
    /// (`sessions.restore: false`).
    pub fn delete_all(&self) {
        let _ = self.tx.send(Command::DeleteAll);
    }

    /// Write every marked session now, interval or not, and wait for it up
    /// to `timeout`: on `SIGTERM`, what fits in the time left. `false` when
    /// the time ran out first.
    pub fn flush(&self, timeout: Duration) -> bool {
        let (done, wait) = mpsc::sync_channel(1);
        self.tx.send(Command::Flush(done)).is_ok() && wait.recv_timeout(timeout).is_ok()
    }

    /// Finish what was sent and end the thread.
    pub fn close(mut self) {
        let _ = self.tx.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Quit);
    }
}

struct Worker {
    store: Store,
    key: Option<Key>,
    lines: u64,
    keep_output: bool,
    schedule: Schedule,
    report: Report,
    failing: bool,
}

impl Worker {
    fn new(store: Store, config: Config, report: Report) -> Self {
        Self {
            store,
            key: None,
            lines: config.lines,
            keep_output: config.keep_output,
            schedule: Schedule::new(&config),
            report,
            failing: false,
        }
    }

    fn run(mut self, rx: Receiver<Command>) {
        // Started with output off: what an earlier daemon sealed, and its
        // key, go now — not only when the switch is turned while running,
        // or secrets would lie on disk for as long as it stays off.
        if !self.keep_output
            && let Err(error) = self.store.delete_outputs()
        {
            tracing::warn!("restore: the output on disk is not deleted: {error}");
        }
        loop {
            let first = match self.schedule.next() {
                Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let mut commands = Vec::new();
            match first {
                Ok(command) => commands.push(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            // Everything already sent is applied before anything is
            // written: a `Kill` queued behind a mark wins over it.
            commands.extend(rx.try_iter());

            let now = Instant::now();
            let (mut flushes, mut quit) = (Vec::new(), false);
            for command in commands {
                match command {
                    Command::Add(id, session, flags) => self.schedule.add(id, session, flags, now),
                    Command::Marked(id) => self.schedule.marked(id, now),
                    Command::Kill(id) => {
                        self.schedule.remove(id);
                        self.delete(id);
                    }
                    Command::Exited(id, last) => self.schedule.exited(id, last, now),
                    Command::Stopping => self.schedule.stopping(now),
                    Command::Key(reply) => {
                        let key = match self.key() {
                            Ok(key) => key,
                            Err(error) => {
                                tracing::warn!("restore: the key does not read: {error}");
                                self.reported(Err(error));
                                None
                            }
                        };
                        let _ = reply.send(key);
                    }
                    Command::Output { keep, lines } => {
                        self.lines = lines;
                        if self.keep_output && !keep {
                            self.key = None;
                            if let Err(error) = self.store.delete_outputs() {
                                tracing::warn!("restore: the output on disk is not deleted: {error}");
                            }
                        }
                        // What every session shows now: one handed over
                        // while output was off may print nothing for hours.
                        if !self.keep_output && keep {
                            self.schedule.mark_all(OUTPUT, now);
                        }
                        self.keep_output = keep;
                    }
                    Command::DeleteAll => {
                        // The key file goes with the folder: kept here, it
                        // would seal what comes after `restore` is on again
                        // under a key no file holds, and the next start
                        // would drop it all.
                        self.key = None;
                        self.schedule.clear();
                        if let Err(error) = self.store.delete_all() {
                            tracing::warn!("restore: the sessions on disk are not deleted: {error}");
                        }
                    }
                    Command::Flush(done) => flushes.push(done),
                    Command::Quit => quit = true,
                }
            }

            let (deletions, writes) = self.schedule.take_due(Instant::now(), !flushes.is_empty());
            for id in deletions {
                self.delete(id);
            }
            for id in writes {
                self.write(id);
            }
            for done in flushes {
                let _ = done.send(());
            }
            if quit {
                return;
            }
        }
    }

    fn delete(&self, id: u64) {
        if let Err(error) = self.store.delete(id) {
            tracing::warn!(session = %format!("{id:x}"), "restore: the record is not deleted: {error}");
        }
    }

    fn write(&mut self, id: u64) {
        let Some((session, flags)) = self.schedule.take_flags(id) else {
            return;
        };
        // Gone without a word — its entry dropped by the daemon before the
        // writer heard: nothing to write, and what is on disk stays its
        // last true state.
        let Some(mut record) = session.record() else { return };
        let mut result = Ok(());
        if flags & OUTPUT != 0 {
            // The key before the terminal: without one it is not even read.
            result = match self.key() {
                Ok(Some(key)) => match output_of(session.as_ref(), id, self.lines) {
                    Some(output) => self.store.write_output(id, &key, &output),
                    None => Ok(()),
                },
                Ok(None) => Ok(()),
                Err(error) => Err(error),
            };
        }
        record.id = id;
        record.version = RECORD_VERSION;
        record.written = crate::unix_now();
        let result = result.and(self.store.write_record(&record));
        let now = Instant::now();
        self.schedule.written(id, now);
        if result.is_err() {
            // Tried again an interval later, as if marked anew: a full disk
            // or a file an antivirus holds is usually gone by then.
            self.schedule.retry(id, flags, now);
        }

        if let Err(error) = &result {
            tracing::warn!(session = %format!("{id:x}"), "restore: the session is not written: {error}");
        }
        self.reported(result);
    }

    /// The key while output is kept: the one this thread holds, else the
    /// one in the key file, made there if there is none. An error when the
    /// file does not read — tried again on the next write.
    fn key(&mut self) -> std::io::Result<Option<Key>> {
        if !self.keep_output {
            return Ok(None);
        }
        if self.key.is_none() {
            self.key = Some(self.store.key()?);
        }
        Ok(self.key.clone())
    }

    /// Every change between "writes fail" and "writes succeed again", to
    /// the daemon.
    fn reported(&mut self, result: std::io::Result<()>) {
        match result {
            Err(error) if !self.failing => {
                self.failing = true;
                (self.report)(Some(&error.to_string()));
            }
            Ok(()) if self.failing => {
                self.failing = false;
                (self.report)(None);
            }
            _ => {}
        }
    }
}

/// The session's output, the expensive half done here, off its lock.
fn output_of(session: &dyn Session, id: u64, lines: u64) -> Option<Output> {
    let Captured { capture, mark_times } = session.capture(lines)?;
    let saved = match capture.finish() {
        Ok(saved) => saved,
        Err(error) => {
            tracing::warn!(session = %format!("{id:x}"), "restore: the output could not be read: {error}");
            return None;
        }
    };
    let marks =
        saved.marks.iter().zip(mark_times).filter_map(|(line, time)| line.map(|line| Mark { line, time })).collect();
    Some(Output { history: saved.history, frame: saved.frame, marks })
}

struct Entry {
    session: Arc<dyn Session>,
    flags: Arc<AtomicU8>,
    last_write: Option<Instant>,
    /// When it is to be written; `None` while nothing is marked.
    due: Option<Instant>,
    /// Its program exited; the record goes at this moment.
    delete_at: Option<Instant>,
}

/// When what happens, with time passed in: the writer's rules without the
/// thread, so they are tested to the instant.
struct Schedule {
    entries: HashMap<u64, Entry>,
    stopping: bool,
    interval: Duration,
    grace: Duration,
}

impl Schedule {
    fn new(config: &Config) -> Self {
        Self { entries: HashMap::new(), stopping: false, interval: config.interval, grace: config.exit_grace }
    }

    fn add(&mut self, id: u64, session: Arc<dyn Session>, flags: Arc<AtomicU8>, now: Instant) {
        self.entries.insert(id, Entry { session, flags, last_write: None, due: None, delete_at: None });
        self.marked(id, now);
    }

    fn marked(&mut self, id: u64, now: Instant) {
        let interval = self.interval;
        if let Some(entry) = self.entries.get_mut(&id)
            && entry.delete_at.is_none()
            && entry.due.is_none()
        {
            entry.due = Some(entry.last_write.map_or(now, |last| (last + interval).max(now)));
        }
    }

    fn exited(&mut self, id: u64, last: Arc<dyn Session>, now: Instant) {
        let (stopping, grace) = (self.stopping, self.grace);
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.session = last;
            if !stopping {
                entry.delete_at = Some(now + grace);
                entry.due = None;
            }
        }
    }

    fn stopping(&mut self, now: Instant) {
        self.stopping = true;
        let ids: Vec<u64> = self.entries.iter().filter(|(_, e)| e.delete_at.is_some()).map(|(id, _)| *id).collect();
        for id in ids {
            let marked = self.entries.get_mut(&id).is_some_and(|entry| {
                entry.delete_at = None;
                entry.flags.load(Ordering::Acquire) != 0
            });
            if marked {
                self.marked(id, now);
            }
        }
    }

    /// Every session not waiting to be deleted, marked with `flag`.
    fn mark_all(&mut self, flag: u8, now: Instant) {
        let ids: Vec<u64> = self.entries.iter().filter(|(_, e)| e.delete_at.is_none()).map(|(id, _)| *id).collect();
        for id in ids {
            self.entries[&id].flags.fetch_or(flag, Ordering::AcqRel);
            self.marked(id, now);
        }
    }

    fn remove(&mut self, id: u64) {
        self.entries.remove(&id);
    }

    fn clear(&mut self) {
        self.entries.clear();
    }

    fn next(&self) -> Option<Instant> {
        self.entries.values().flat_map(|entry| [entry.due, entry.delete_at]).flatten().min()
    }

    /// Deletions and writes whose time has come; with `all`, every marked
    /// session is written now, as a flush wants.
    fn take_due(&mut self, now: Instant, all: bool) -> (Vec<u64>, Vec<u64>) {
        let deletions: Vec<u64> =
            self.entries.iter().filter(|(_, e)| e.delete_at.is_some_and(|at| at <= now)).map(|(id, _)| *id).collect();
        for id in &deletions {
            self.entries.remove(id);
        }
        let mut writes = Vec::new();
        for (id, entry) in &mut self.entries {
            let due = entry.due.is_some_and(|at| at <= now);
            let flushed = all && entry.delete_at.is_none() && entry.flags.load(Ordering::Acquire) != 0;
            if due || flushed {
                entry.due = None;
                writes.push(*id);
            }
        }
        (deletions, writes)
    }

    /// The session and what was marked, the marks cleared: a mark made from
    /// here on asks for another write.
    fn take_flags(&mut self, id: u64) -> Option<(Arc<dyn Session>, u8)> {
        let entry = self.entries.get(&id)?;
        let flags = entry.flags.swap(0, Ordering::AcqRel);
        (flags != 0).then(|| (entry.session.clone(), flags))
    }

    fn retry(&mut self, id: u64, flags: u8, now: Instant) {
        if let Some(entry) = self.entries.get(&id) {
            entry.flags.fetch_or(flags, Ordering::AcqRel);
            self.marked(id, now);
        }
    }

    fn written(&mut self, id: u64, now: Instant) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.last_write = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use ghostty_vt::Term;

    use super::*;
    use crate::store::OutputState;

    /// Says a capture began; holds it until released.
    type Gate = (Mutex<Sender<()>>, Mutex<Receiver<()>>);

    /// A session with a real terminal. `gate`, when set, holds a capture
    /// until the test lets it go, and says when one has begun.
    struct TermSession {
        id: u64,
        term: Mutex<Term>,
        captures: Mutex<usize>,
        gate: Option<Gate>,
    }

    impl TermSession {
        fn new(id: u64, text: &str) -> Arc<Self> {
            let mut term = Term::new(80, 24, 1_000);
            term.feed(text.as_bytes());
            Arc::new(Self { id, term: Mutex::new(term), captures: Mutex::new(0), gate: None })
        }

        fn captures(&self) -> usize {
            *self.captures.lock().unwrap()
        }
    }

    impl Session for TermSession {
        fn record(&self) -> Option<Record> {
            Some(Record {
                name: Some("named".into()),
                order: 42,
                cwd: Some(PathBuf::from("/home/person")),
                cols: 100,
                rows: 30,
                ..Record::new(self.id)
            })
        }

        fn capture(&self, lines: u64) -> Option<Captured> {
            *self.captures.lock().unwrap() += 1;
            if let Some((began, release)) = &self.gate {
                began.lock().unwrap().send(()).unwrap();
                release.lock().unwrap().recv().unwrap();
            }
            let capture = self.term.lock().unwrap().capture_output(lines, &[]).ok()?;
            Some(Captured { capture, mark_times: Vec::new() })
        }
    }

    fn quick() -> Config {
        Config { interval: Duration::from_millis(50), ..Config::default() }
    }

    fn started(dir: &std::path::Path, config: Config) -> (Writer, Store) {
        let store = Store::in_state_dir(dir);
        (Writer::start(store.clone(), config, |_| {}).unwrap(), store)
    }

    const WAIT: Duration = Duration::from_secs(10);

    /// A session is written whole when it is handed over — what it shows
    /// already included: one that sits idle for hours after restore was
    /// turned on still comes back with its screen — and after that its
    /// terminal is read only after output.
    #[test]
    fn a_session_is_written_whole_when_it_appears_and_read_again_only_after_output() {
        let temp = tempfile::tempdir().unwrap();
        let (writer, store) = started(temp.path(), quick());
        let session = TermSession::new(0x1d, "hello\r\n");
        let handle = writer.add(0x1d, session.clone());
        assert!(writer.flush(WAIT));
        assert_eq!(session.captures(), 1);
        let saved = store.load(Some(&store.key().unwrap()));
        let OutputState::Read(output) = &saved[0].output else { panic!("{:?}", saved[0].output) };
        assert!(String::from_utf8_lossy(&output.history).contains("hello"));
        assert!(saved[0].record.written > 0);

        assert!(writer.flush(WAIT));
        assert_eq!(session.captures(), 1, "nothing marked, nothing read");

        session.term.lock().unwrap().feed(b"again\r\n");
        handle.output();
        assert!(writer.flush(WAIT));
        assert_eq!(session.captures(), 2);
        let saved = store.load(Some(&store.key().unwrap()));
        let OutputState::Read(output) = &saved[0].output else { panic!("{:?}", saved[0].output) };
        assert!(String::from_utf8_lossy(&output.history).contains("again"));
        writer.close();
    }

    #[test]
    fn closing_the_session_deletes_it_now_and_a_late_mark_does_not_bring_it_back() {
        let temp = tempfile::tempdir().unwrap();
        let (writer, store) = started(temp.path(), quick());
        let handle = writer.add(7, TermSession::new(7, "x"));
        handle.output();
        assert!(writer.flush(WAIT));
        assert!(store.dir(7).exists());

        writer.kill(7);
        handle.output();
        handle.changed();
        assert!(writer.flush(WAIT));
        assert!(!store.dir(7).exists());
        writer.close();
    }

    #[test]
    fn closing_during_a_write_does_not_bring_the_session_back() {
        let temp = tempfile::tempdir().unwrap();
        let (writer, store) = started(temp.path(), quick());
        let (began_tx, began) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let mut session = TermSession::new(3, "output\r\n");
        Arc::get_mut(&mut session).unwrap().gate = Some((Mutex::new(began_tx), Mutex::new(release_rx)));
        let handle = writer.add(3, session);
        handle.output();

        // The writer is inside the capture, its files not renamed yet.
        began.recv_timeout(WAIT).expect("the write began");
        writer.kill(3);
        release.send(()).unwrap();
        assert!(writer.flush(WAIT));
        assert!(!store.dir(3).exists(), "the write finished first, and the delete after it");
        writer.close();
    }

    #[test]
    fn an_exited_session_is_kept_through_the_grace_and_deleted_after() {
        let temp = tempfile::tempdir().unwrap();
        let grace = Duration::from_millis(200);
        let config = Config { exit_grace: grace, ..quick() };
        let (writer, store) = started(temp.path(), config);
        let session = TermSession::new(1, "a");
        writer.add(1, session.clone()).output();
        assert!(writer.flush(WAIT));

        let exited = Instant::now();
        writer.exited(1, session);
        assert!(writer.flush(WAIT));
        let kept = store.dir(1).exists();
        // A look that came after the grace — a loaded machine — says
        // nothing of it.
        assert!(kept || exited.elapsed() >= grace, "not before the grace is over");
        let deadline = Instant::now() + WAIT;
        while store.dir(1).exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            assert!(writer.flush(WAIT));
        }
        assert!(!store.dir(1).exists());
        writer.close();
    }

    #[test]
    fn a_daemon_that_begins_to_stop_keeps_the_exited_sessions() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config { exit_grace: Duration::from_millis(100), ..quick() };
        let (writer, store) = started(temp.path(), config);
        let (one, two) = (TermSession::new(1, "a"), TermSession::new(2, "b"));
        writer.add(1, one.clone()).output();
        writer.add(2, two.clone()).output();
        assert!(writer.flush(WAIT));

        writer.exited(1, one);
        writer.stopping();
        writer.exited(2, two);
        std::thread::sleep(Duration::from_millis(400));
        assert!(writer.flush(WAIT));
        assert!(store.dir(1).exists(), "exited before the stop began");
        assert!(store.dir(2).exists(), "exited after");
        writer.close();
    }

    /// A key file that does not read is not replaced: records are written,
    /// the output on disk is left as it is, the terminal is not even read,
    /// and the failure is reported — until the file reads again, when the
    /// same key seals the new output.
    #[cfg(unix)]
    #[test]
    fn a_key_file_that_does_not_read_leaves_the_output_alone() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        let key = store.key().unwrap();
        store.write_record(&Record::new(4)).unwrap();
        store.write_output(4, &key, &Output { history: b"before the reboot".to_vec(), ..Output::default() }).unwrap();
        let before = std::fs::read(store.dir(4).join("output.bin")).unwrap();
        let key_file = store.root().join("key");
        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&key_file).is_ok() {
            return; // root reads it all the same
        }

        let reports = Arc::new(Mutex::new(Vec::new()));
        let heard = reports.clone();
        let writer =
            Writer::start(store.clone(), quick(), move |why| heard.lock().unwrap().push(why.is_some())).unwrap();
        assert_eq!(writer.key(), None);
        let session = TermSession::new(4, "after");
        writer.add(4, session.clone()).output();
        assert!(writer.flush(WAIT));
        assert_eq!(std::fs::read(store.dir(4).join("output.bin")).unwrap(), before);
        assert!(store.dir(4).join("record.json").is_file());
        assert_eq!(session.captures(), 0, "without a key the terminal is not even read");
        assert_eq!(*reports.lock().unwrap(), [true]);

        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        writer.add(4, session.clone()).output();
        assert!(writer.flush(WAIT));
        assert_eq!(writer.key(), Some(key.clone()), "the same key, not a new one");
        assert_ne!(std::fs::read(store.dir(4).join("output.bin")).unwrap(), before, "new output over the old");
        assert_eq!(*reports.lock().unwrap(), [true, false]);
        writer.close();
    }

    /// Started with output off, the writer deletes what an earlier daemon
    /// sealed and its key at once; the records stay.
    #[test]
    fn started_with_output_off_it_deletes_the_output_and_the_key() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        let key = store.key().unwrap();
        store.write_record(&Record::new(3)).unwrap();
        store.write_output(3, &key, &Output { history: b"secret".to_vec(), ..Output::default() }).unwrap();

        let writer = Writer::start(store.clone(), Config { keep_output: false, ..quick() }, |_| {}).unwrap();
        assert!(writer.flush(WAIT));
        assert!(!store.dir(3).join("output.bin").exists());
        assert!(!store.root().join("key").exists());
        assert!(store.dir(3).join("record.json").is_file());
        writer.close();
    }

    #[test]
    fn turning_output_off_deletes_it_and_writes_records_only() {
        let temp = tempfile::tempdir().unwrap();
        let (writer, store) = started(temp.path(), quick());
        let session = TermSession::new(2, "secret\r\n");
        let handle = writer.add(2, session.clone());
        assert!(writer.flush(WAIT));
        assert!(store.dir(2).join("output.bin").is_file());

        writer.set_output(false, 2_000);
        handle.output();
        handle.changed();
        assert!(writer.flush(WAIT));
        assert!(!store.dir(2).join("output.bin").exists(), "deleted, and not written again");
        assert!(store.dir(2).join("record.json").is_file(), "the record stays");
        assert_eq!(session.captures(), 1, "nor is the terminal read for it");
        assert!(!store.root().join("key").exists(), "the key goes with the output");

        writer.set_output(true, 2_000);
        assert!(writer.flush(WAIT));
        assert!(store.dir(2).join("output.bin").is_file(), "on again: the screen as it is now, under a new key");
        writer.close();
    }

    /// `restore` off takes the key file with the folder; on again, what is
    /// written is sealed under a key that is on disk, not the one the
    /// writer held before.
    #[test]
    fn after_everything_is_deleted_output_is_sealed_under_a_key_on_disk() {
        let temp = tempfile::tempdir().unwrap();
        let (writer, store) = started(temp.path(), quick());
        writer.add(1, TermSession::new(1, "before\r\n"));
        assert!(writer.flush(WAIT));
        writer.delete_all();
        writer.add(1, TermSession::new(1, "after\r\n"));
        assert!(writer.flush(WAIT));
        writer.close();

        let saved = store.load(Some(&store.key().unwrap()));
        assert!(matches!(&saved[0].output, OutputState::Read(_)), "{:?}", saved[0].output);
    }

    #[test]
    fn a_failing_write_is_reported_until_one_succeeds() {
        let temp = tempfile::tempdir().unwrap();
        // The state folder is a file: nothing can be written under it.
        let blocked = temp.path().join("state");
        std::fs::write(&blocked, b"").unwrap();
        let reports = Arc::new(Mutex::new(Vec::new()));
        let heard = reports.clone();
        let writer = Writer::start(Store::in_state_dir(&blocked), quick(), move |why| {
            heard.lock().unwrap().push(why.map(str::to_string));
        })
        .unwrap();
        writer.add(1, TermSession::new(1, "a")).output();
        writer.add(2, TermSession::new(2, "b")).output();
        assert!(writer.flush(WAIT));
        std::fs::remove_file(&blocked).unwrap();
        writer.add(3, TermSession::new(3, "c")).output();
        assert!(writer.flush(WAIT));
        let reports = reports.lock().unwrap();
        assert_eq!(reports.len(), 2, "once failing, once well again: {reports:?}");
        assert!(reports[0].is_some() && reports[1].is_none());
        writer.close();
    }

    /// The daemon holds its sessions weakly and lets an exited one go at
    /// once. The writer holds what it was handed at the exit, so a stop
    /// within the grace writes the session as it last was, its last output
    /// with it — not a record made up from nothing (no name, no folder,
    /// 80×24, first in the list).
    #[test]
    fn an_exited_session_kept_by_a_stop_keeps_its_true_record() {
        struct Weakly(std::sync::Weak<TermSession>);
        impl Session for Weakly {
            fn record(&self) -> Option<Record> {
                self.0.upgrade()?.record()
            }
            fn capture(&self, lines: u64) -> Option<Captured> {
                self.0.upgrade()?.capture(lines)
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let (writer, store) = started(temp.path(), quick());
        let session = TermSession::new(5, "first\r\n");
        let handle = writer.add(5, Arc::new(Weakly(Arc::downgrade(&session))));
        assert!(writer.flush(WAIT));
        session.term.lock().unwrap().feed(b"last words\r\n");
        handle.output();
        writer.exited(5, session.clone());
        drop(session);
        writer.stopping();
        assert!(writer.flush(WAIT));

        let saved = store.load(Some(&store.key().unwrap()));
        let [saved] = saved.as_slice() else { panic!("{saved:?}") };
        assert_eq!(saved.record.name.as_deref(), Some("named"));
        assert_eq!((saved.record.order, saved.record.cols, saved.record.rows), (42, 100, 30));
        assert_eq!(saved.record.cwd.as_deref(), Some(std::path::Path::new("/home/person")));
        let OutputState::Read(output) = &saved.output else { panic!("{:?}", saved.output) };
        assert!(String::from_utf8_lossy(&output.history).contains("last words"));
        writer.close();
    }

    /// A session that is gone with nobody saying so is not written at all:
    /// the disk keeps its last true record.
    #[test]
    fn a_session_that_is_gone_is_not_written() {
        struct Gone;
        impl Session for Gone {
            fn record(&self) -> Option<Record> {
                None
            }
            fn capture(&self, _: u64) -> Option<Captured> {
                None
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let (writer, store) = started(temp.path(), quick());
        writer.add(6, Arc::new(Gone));
        assert!(writer.flush(WAIT));
        assert!(!store.dir(6).exists());
        writer.close();
    }

    struct Idle;

    impl Session for Idle {
        fn record(&self) -> Option<Record> {
            Some(Record::new(0))
        }

        fn capture(&self, _: u64) -> Option<Captured> {
            None
        }
    }

    fn schedule() -> (Schedule, Instant) {
        (Schedule::new(&Config::default()), Instant::now())
    }

    fn mark(schedule: &mut Schedule, id: u64, now: Instant) {
        schedule.entries[&id].flags.fetch_or(OUTPUT, Ordering::AcqRel);
        schedule.marked(id, now);
    }

    fn write(schedule: &mut Schedule, now: Instant) -> Vec<u64> {
        let (_, writes) = schedule.take_due(now, false);
        for id in &writes {
            schedule.take_flags(*id);
            schedule.written(*id, now);
        }
        writes
    }

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn a_session_is_written_at_most_once_in_five_seconds() {
        let (mut schedule, t0) = schedule();
        schedule.add(1, Arc::new(Idle), Arc::new(AtomicU8::new(META)), t0);
        assert_eq!(write(&mut schedule, t0), [1], "a new session is written at once");

        mark(&mut schedule, 1, t0 + S(1));
        assert_eq!(schedule.next(), Some(t0 + S(5)));
        assert!(write(&mut schedule, t0 + S(4)).is_empty());
        mark(&mut schedule, 1, t0 + S(4));
        assert_eq!(write(&mut schedule, t0 + S(5)), [1], "one write for both marks");

        assert_eq!(schedule.next(), None, "nothing marked, nothing planned");
        mark(&mut schedule, 1, t0 + S(60));
        assert_eq!(write(&mut schedule, t0 + S(60)), [1], "after a quiet spell, at once");
    }

    #[test]
    fn an_exit_deletes_after_ten_seconds_unless_the_daemon_stops_first() {
        let (mut schedule, t0) = schedule();
        for id in [1, 2] {
            schedule.add(id, Arc::new(Idle), Arc::new(AtomicU8::new(0)), t0);
        }
        schedule.exited(1, Arc::new(Idle), t0);
        schedule.exited(2, Arc::new(Idle), t0 + S(5));
        assert_eq!(schedule.take_due(t0 + S(9), false).0, Vec::<u64>::new());
        assert_eq!(schedule.take_due(t0 + S(10), false).0, [1]);

        schedule.stopping(t0 + S(12));
        assert_eq!(schedule.take_due(t0 + S(60), false).0, Vec::<u64>::new(), "the stop called it off");
        schedule.exited(2, Arc::new(Idle), t0 + S(61));
        assert_eq!(schedule.take_due(t0 + S(120), false).0, Vec::<u64>::new(), "and exits during it delete nothing");
    }

    #[test]
    fn an_exited_session_is_not_written_while_it_waits_to_be_deleted() {
        let (mut schedule, t0) = schedule();
        schedule.add(1, Arc::new(Idle), Arc::new(AtomicU8::new(0)), t0);
        schedule.exited(1, Arc::new(Idle), t0);
        mark(&mut schedule, 1, t0 + S(1));
        assert!(schedule.take_due(t0 + S(2), true).1.is_empty(), "not even by a flush");

        schedule.stopping(t0 + S(3));
        assert_eq!(schedule.take_due(t0 + S(3), true).1, [1], "kept by the stop, its last output is written");
    }
}
