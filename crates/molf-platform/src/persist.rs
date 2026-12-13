//! One JSON document on disk that survives `kill -9`.
//!
//! Written whole by a background thread behind a debounce with a ceiling, the
//! first write immediate, each write the full ritual of [`atomic::write`].
//! One writer per file, and only after [`load`] has looked at it: the window
//! has one for `windows.json`, the daemon one for `net/devices.json`.
//! Sessions never go through here: a terminal's screen and scrollback
//! are never written, not even into the temp file.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::atomic;

/// How long a change waits for the next one before it is written. A target
/// for a healthy disk, not a promise about power loss.
pub const DEBOUNCE: Duration = Duration::from_millis(200);

/// A change never waits longer than this behind a stream of later ones:
/// as measured, it is the most that a crash can lose.
pub const CEILING: Duration = Duration::from_millis(300);

/// How long an orderly exit waits for the last write. Past it the process
/// leaves anyway: a stuck disk must not turn Quit into a hang.
const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// Permission to write one state file, and the only way to get a [`Writer`].
///
/// Handed out by [`load`] only when nothing on disk would be lost by writing:
/// there was no file, the file was read, or it was moved aside. A file that
/// could be neither read nor moved yields none, so no writer can replace the
/// evidence — the type says so, not a promise in a comment.
#[derive(Debug)]
pub struct Clearance {
    path: PathBuf,
}

/// What was found where the state should be.
#[derive(Debug)]
pub enum Loaded<T> {
    Absent(Clearance),
    Ok(T, Clearance),
    /// Not a document of ours, or written by a newer molf. Moved aside as
    /// evidence, never overwritten in place: the caller starts safe and
    /// says so.
    SetAside {
        kept_as: PathBuf,
        reason: String,
        clearance: Clearance,
    },
    /// Could not be read, or could not be moved aside. It stays where it is,
    /// and without a clearance nothing replaces it: the caller runs without
    /// saving and says so. Unreadable is not the same as absent — the file
    /// may be fine once a permission is fixed.
    Kept {
        reason: String,
    },
}

/// Documents carry their version so that a file from the future is recognised
/// before its fields are misread.
pub trait Versioned {
    const VERSION: u32;
}

/// Only the version, read before the document: a newer molf may have changed
/// what a field means, and parsing the whole of it with today's types would
/// either fail with a misleading error or, worse, succeed.
#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    version: u32,
}

pub fn load<T: DeserializeOwned + Versioned>(path: &Path) -> Loaded<T> {
    let clearance = || Clearance { path: path.to_path_buf() };
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Loaded::Absent(clearance()),
        Err(error) => return Loaded::Kept { reason: error.to_string() },
    };
    let reason = match serde_json::from_slice::<Probe>(&bytes) {
        Ok(probe) if probe.version > T::VERSION => {
            format!("written by a newer version ({} > {})", probe.version, T::VERSION)
        }
        Ok(_) => match serde_json::from_slice::<T>(&bytes) {
            Ok(value) => return Loaded::Ok(value, clearance()),
            Err(error) => error.to_string(),
        },
        Err(error) => error.to_string(),
    };
    match set_aside(path) {
        Ok(kept_as) => Loaded::SetAside { kept_as, reason, clearance: clearance() },
        Err(error) => Loaded::Kept { reason: format!("{reason}; could not be set aside: {error}") },
    }
}

/// `state.json` → `state.json.unusable-<seconds>`, with a counter after it
/// when that name is taken: two bad starts within one second must not have
/// the second evidence replace the first, and `rename` replaces silently.
/// Checking before renaming races with nobody: one file has one writing
/// process.
fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let base = path.file_name().unwrap_or_default().to_os_string();
    let kept = (0u32..)
        .map(|n| {
            let mut name = base.clone();
            match n {
                0 => name.push(format!(".unusable-{stamp}")),
                n => name.push(format!(".unusable-{stamp}-{n}")),
            }
            path.with_file_name(name)
        })
        .find(|candidate| fs::symlink_metadata(candidate).is_err())
        .expect("an unbounded range has a free name");
    fs::rename(path, &kept)?;
    Ok(kept)
}

/// A document on its way to the disk: its bytes, or what makes them.
type Document = Box<dyn FnOnce() -> Result<Vec<u8>, String> + Send>;

enum Job {
    Save(Document),
    Flush(Sender<()>),
}

/// Hears the reason writing fails, and `None` once it works again.
type Report = Box<dyn Fn(Option<&str>) + Send + Sync>;

/// Why the last write failed, and whom to tell when that changes.
struct Errors {
    last: Mutex<Option<String>>,
    report: Report,
}

impl Errors {
    /// Reported only when it changes: a disk that stays full is one problem,
    /// not one per debounced change.
    fn set(&self, error: Option<String>) {
        let mut last = self.last.lock().unwrap();
        if *last != error {
            (self.report)(error.as_deref());
            *last = error;
        }
    }
}

/// How soon a document that failed to be written is tried again when nothing
/// newer comes along. A full disk may be freed at any moment, and the last
/// change must not wait for another change to reach the disk; slower than the
/// debounce, since each attempt against a disk that stays full is wasted.
const RETRY: Duration = Duration::from_secs(5);

/// The writer thread's side of the file.
struct Disk {
    path: PathBuf,
    errors: Arc<Errors>,
    /// What is on disk now, as far as this writer knows: the same bytes
    /// again are not written.
    last_written: Option<Vec<u8>>,
    /// The newest document, when writing it failed. It stays until it is
    /// written or replaced: dropping it would lose the last change for good,
    /// since its owner does not hand over the same document twice.
    unwritten: Option<Vec<u8>>,
}

impl Disk {
    /// The newest document if there is one, else the one that failed.
    fn catch_up(&mut self, pending: Option<Document>) {
        match pending {
            Some(document) => self.write(document),
            None => {
                if let Some(bytes) = self.unwritten.take() {
                    self.write_bytes(bytes);
                }
            }
        }
    }

    fn write(&mut self, document: Document) {
        match document() {
            Ok(bytes) => self.write_bytes(bytes),
            Err(error) => self.errors.set(Some(error)),
        }
    }

    fn write_bytes(&mut self, bytes: Vec<u8>) {
        // Newer than anything that failed, whatever becomes of it.
        self.unwritten = None;
        if self.last_written.as_deref() == Some(&bytes[..]) {
            return;
        }
        match atomic::write(&self.path, &bytes) {
            Ok(()) => {
                self.errors.set(None);
                self.last_written = Some(bytes);
            }
            // The previous valid file is still there: the rename never
            // happened. The error is kept for the owner to show, and the
            // document for the next attempt.
            Err(error) => {
                self.errors.set(Some(error.to_string()));
                self.unwritten = Some(bytes);
            }
        }
    }
}

/// What the owner pays per change: a serialisation and a channel send — or,
/// with [`Writer::save_owned`], only the send: the document is serialised on
/// the writer's thread, and a document replaced before it is written is never
/// serialised at all.
pub struct Writer {
    /// The file, for the log only: the writer's thread has it to write.
    path: PathBuf,
    sender: Sender<Job>,
    errors: Arc<Errors>,
}

impl Writer {
    pub fn start(clearance: Clearance) -> Self {
        Self::reporting(clearance, |_| {})
    }

    /// As `start`, and `report` hears every change of [`last_error`]: the
    /// reason when writing starts to fail, `None` once it works again. Called
    /// on the writer's thread, and must not wait for anything that waits for
    /// the writer.
    ///
    /// [`last_error`]: Writer::last_error
    pub fn reporting(clearance: Clearance, report: impl Fn(Option<&str>) + Send + Sync + 'static) -> Self {
        let Clearance { path } = clearance;
        let file = path.clone();
        let (sender, receiver) = channel::<Job>();
        let errors = Arc::new(Errors { last: Mutex::new(None), report: Box::new(report) });
        let written = errors.clone();
        thread::Builder::new()
            .name("state-writer".into())
            .spawn(move || {
                let mut disk = Disk { path, errors: written, last_written: None, unwritten: None };
                let mut pending: Option<Document> = None;
                let mut first_deferred: Option<Instant> = None;
                let mut written_once = false;
                loop {
                    let timeout = match (&pending, first_deferred) {
                        (Some(_), Some(since)) => {
                            let waited = since.elapsed();
                            if waited >= CEILING { Duration::ZERO } else { DEBOUNCE.min(CEILING - waited) }
                        }
                        _ if disk.unwritten.is_some() => RETRY,
                        // Nothing pending: sleep until somebody has something.
                        _ => Duration::from_secs(3600),
                    };
                    match receiver.recv_timeout(timeout) {
                        Ok(Job::Save(document)) => {
                            if !written_once {
                                written_once = true;
                                disk.write(document);
                                continue;
                            }
                            first_deferred.get_or_insert_with(Instant::now);
                            pending = Some(document);
                        }
                        Ok(Job::Flush(done)) => {
                            disk.catch_up(pending.take());
                            first_deferred = None;
                            let _ = done.send(());
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            disk.catch_up(pending.take());
                            first_deferred = None;
                        }
                        Err(RecvTimeoutError::Disconnected) => {
                            disk.catch_up(pending.take());
                            break;
                        }
                    }
                }
            })
            .expect("state writer thread");
        Self { path: file, sender, errors }
    }

    pub fn save<T: Serialize>(&self, document: &T) {
        match serde_json::to_vec_pretty(document) {
            Ok(bytes) => {
                let _ = self.sender.send(Job::Save(Box::new(move || Ok(bytes))));
            }
            Err(error) => self.errors.set(Some(error.to_string())),
        }
    }

    /// The same, for an owner whose thread must not serialise (the window's):
    /// the document moves to the writer's thread and is turned into
    /// bytes there, when it is written.
    pub fn save_owned<T: Serialize + Send + 'static>(&self, document: T) {
        let _ = self
            .sender
            .send(Job::Save(Box::new(move || serde_json::to_vec_pretty(&document).map_err(|e| e.to_string()))));
    }

    /// Write whatever is pending, now. For the orderly exit.
    pub fn flush(&self) {
        let (tx, rx) = channel();
        // Either way the last save may not be on disk, and the process
        // is about to leave: the log is the only one left to tell.
        let flushed = match self.sender.send(Job::Flush(tx)) {
            Ok(()) => rx.recv_timeout(FLUSH_WAIT).map_err(|error| error.to_string()),
            Err(_) => Err("its writer is gone".to_string()),
        };
        if let Err(why) = flushed {
            tracing::warn!(file = %self.path.display(), "the last save may be lost, not written before leaving: {why}");
        }
    }

    /// The last write failed, and this is why. `None` once a write succeeds.
    pub fn last_error(&self) -> Option<String> {
        self.errors.last.lock().unwrap().clone()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    struct Doc {
        version: u32,
        n: u64,
    }
    impl Versioned for Doc {
        const VERSION: u32 = 2;
    }

    fn read(path: &Path) -> Doc {
        match load::<Doc>(path) {
            Loaded::Ok(doc, _) => doc,
            other => panic!("{other:?}"),
        }
    }

    fn writer(path: &Path) -> Writer {
        match load::<Doc>(path) {
            Loaded::Absent(clearance) | Loaded::Ok(_, clearance) => Writer::start(clearance),
            other => panic!("{other:?}"),
        }
    }

    /// Polls until `done` holds; a condition, not a guess at how long a
    /// thread needs on a loaded machine.
    fn until(done: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if done() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        done()
    }

    fn holds(path: &Path, n: u64) -> bool {
        matches!(load::<Doc>(path), Loaded::Ok(doc, _) if doc.n == n)
    }

    #[test]
    fn the_first_save_lands_immediately_and_the_rest_by_the_ceiling() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("daemon/state.json");
        let writer = writer(&path);
        let asked = Instant::now();
        writer.save(&Doc { version: 2, n: 1 });
        assert!(until(|| holds(&path, 1)));
        assert!(asked.elapsed() < DEBOUNCE, "the first write does not wait for the debounce");
        for n in 2..40 {
            writer.save(&Doc { version: 2, n });
            thread::sleep(Duration::from_millis(10));
        }
        assert!(until(|| holds(&path, 39)));
    }

    #[test]
    fn a_file_from_the_future_or_garbage_is_kept_as_evidence_not_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state.json");
        // The third is from the future and would not even parse as today's
        // document: the version is read first, so it is not called garbage.
        let future = &b"{\"version\": 99, \"n\": \"many\"}"[..];
        for content in [&b"{\"version\": 99, \"n\": 1}"[..], b"not json", future] {
            fs::write(&path, content).unwrap();
            let Loaded::SetAside { kept_as, reason, clearance } = load::<Doc>(&path) else {
                panic!("should be set aside")
            };
            if content == future {
                assert!(reason.contains("newer"), "{reason}");
            }
            assert_ne!(kept_as, path);
            assert_eq!(fs::read(&kept_as).unwrap(), content, "the evidence is intact");
            assert!(!path.exists(), "and a fresh start does not collide with it");
            let writer = Writer::start(clearance);
            writer.save(&Doc { version: 2, n: 5 });
            writer.flush();
            assert_eq!(fs::read(&kept_as).unwrap(), content, "the fresh start leaves it alone");
            fs::remove_file(kept_as).unwrap();
        }
    }

    #[test]
    fn two_bad_starts_in_one_second_keep_both_pieces_of_evidence() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state.json");
        let mut kept = Vec::new();
        for content in ["first", "second"] {
            fs::write(&path, content).unwrap();
            let Loaded::SetAside { kept_as, .. } = load::<Doc>(&path) else { panic!("should be set aside") };
            kept.push(kept_as);
        }
        assert_ne!(kept[0], kept[1]);
        assert_eq!(fs::read_to_string(&kept[0]).unwrap(), "first");
        assert_eq!(fs::read_to_string(&kept[1]).unwrap(), "second");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_gets_no_writer() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state.json");
        fs::write(&path, "{\"version\":2,\"n\":7}").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads through any mode; the case does not exist for it.
        if fs::read(&path).is_ok() {
            return;
        }
        assert!(matches!(load::<Doc>(&path), Loaded::Kept { .. }), "no clearance, so no writer");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read(&path).n, 7, "untouched, and fine once the permission is fixed");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_set_aside_gets_no_writer() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("state");
        fs::create_dir(&dir).unwrap();
        let path = dir.join("state.json");
        fs::write(&path, "not json").unwrap();
        // A directory that cannot be written: the rename fails.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        let loaded = load::<Doc>(&path);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        if fs::read_dir(&dir).unwrap().count() > 1 {
            return; // root: the directory was writable after all
        }
        assert!(matches!(loaded, Loaded::Kept { .. }), "{loaded:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "not json");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_write_is_reported_and_leaves_the_previous_file() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("state");
        let path = dir.join("state.json");
        atomic::write(&path, b"{\"version\":2,\"n\":7}").unwrap();
        let writer = writer(&path);
        // A directory that cannot be written makes the write fail at its
        // first step, which is as close to a full disk as a test gets.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        writer.save(&Doc { version: 2, n: 8 });
        writer.flush();
        let error = writer.last_error();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        if error.is_none() && read(&path).n == 8 {
            return; // root: the directory was writable after all
        }
        assert!(error.is_some());
        assert_eq!(read(&path).n, 7, "the previous valid version is untouched");
    }

    #[cfg(unix)]
    #[test]
    fn a_document_that_failed_to_be_written_is_written_by_the_next_flush() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("state");
        let path = dir.join("state.json");
        atomic::write(&path, b"{\"version\":2,\"n\":7}").unwrap();
        let writer = writer(&path);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        writer.save(&Doc { version: 2, n: 8 });
        writer.flush();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        if writer.last_error().is_none() {
            return; // root: the directory was writable after all
        }
        // Nothing new is saved: its owner has handed this document over
        // once, and will not again.
        writer.flush();
        assert_eq!(read(&path).n, 8, "the failed document was kept and written");
        assert!(writer.last_error().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_failure_is_reported_once_and_so_is_the_recovery() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("state");
        let path = dir.join("state.json");
        atomic::write(&path, b"{\"version\":2,\"n\":7}").unwrap();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let writer = {
            let heard = heard.clone();
            let Loaded::Ok(_, clearance) = load::<Doc>(&path) else { panic!() };
            Writer::reporting(clearance, move |error| heard.lock().unwrap().push(error.is_some()))
        };
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        for n in [8, 9] {
            writer.save(&Doc { version: 2, n });
            writer.flush();
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        if read(&path).n == 9 {
            return; // root: the directory was writable after all
        }
        writer.save(&Doc { version: 2, n: 10 });
        writer.flush();
        assert_eq!(read(&path).n, 10);
        assert_eq!(*heard.lock().unwrap(), vec![true, false], "one failure, one recovery");
    }

    #[test]
    fn an_owned_document_is_written_like_a_borrowed_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let writer = writer(&path);
        writer.save_owned(Doc { version: 2, n: 1 });
        writer.save_owned(Doc { version: 2, n: 2 });
        writer.flush();
        assert!(holds(&path, 2));
    }

    #[test]
    fn flush_writes_what_is_pending() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state.json");
        let writer = writer(&path);
        writer.save(&Doc { version: 2, n: 1 });
        writer.save(&Doc { version: 2, n: 2 });
        writer.flush();
        assert_eq!(read(&path).n, 2);
    }
}
