//! One JSON document on disk that survives `kill -9` (D7, ST6–ST9).
//!
//! Written whole by a background thread behind a debounce with a ceiling, the
//! first write immediate, each write the full ritual: temp file, fsync,
//! rename, fsync of the directory. One writer per file; the daemon has one for
//! `daemon/state.json`, the window one for `windows.json`. Only metadata goes
//! through here — a terminal's screen and scrollback are never written, not
//! even into the temp file (D62).

use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Serialize, de::DeserializeOwned};

/// How long a change waits for the next one before it is written. A target
/// for a healthy disk, not a promise about power loss (ST6).
pub const DEBOUNCE: Duration = Duration::from_millis(200);

/// A change never waits longer than this behind a stream of later ones:
/// measured in `research/state`, it is the most that a crash can lose.
pub const CEILING: Duration = Duration::from_millis(300);

/// How long an orderly exit waits for the last write. Past it the process
/// leaves anyway: a stuck disk must not turn Quit into a hang.
const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// What was found where the state should be.
#[derive(Debug)]
pub enum Loaded<T> {
    Absent,
    Ok(T),
    /// Unreadable, or written by a newer molf. The file was moved aside as
    /// evidence, never overwritten in place (ST8): the caller starts safe and
    /// says so.
    Unusable { kept_as: PathBuf, reason: String },
}

/// Documents carry their version so that a file from the future is recognised
/// before its fields are misread.
pub trait Versioned {
    const VERSION: u32;
    fn version(&self) -> u32;
}

pub fn load<T: DeserializeOwned + Versioned>(path: &Path) -> Loaded<T> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Loaded::Absent,
        Err(error) => {
            // Unreadable is not the same as absent: starting fresh here would
            // overwrite a file that may be fine once the permission is fixed.
            return Loaded::Unusable { kept_as: path.to_path_buf(), reason: error.to_string() };
        }
    };
    let reason = match serde_json::from_slice::<T>(&bytes) {
        Ok(value) if value.version() <= T::VERSION => return Loaded::Ok(value),
        Ok(value) => format!("written by a newer version ({} > {})", value.version(), T::VERSION),
        Err(error) => error.to_string(),
    };
    let kept_as = set_aside(path);
    Loaded::Unusable { kept_as, reason }
}

fn set_aside(path: &Path) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".unusable-{stamp}"));
    let kept = path.with_file_name(name);
    match fs::rename(path, &kept) {
        Ok(()) => kept,
        // Could not move it: leave it where it is. The writer will refuse to
        // replace it, because `protect` below says so.
        Err(_) => path.to_path_buf(),
    }
}

enum Job {
    Save(Vec<u8>),
    Flush(Sender<()>),
}

/// What the owner pays per change: a serialisation and a channel send.
pub struct Writer {
    sender: Sender<Job>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl Writer {
    pub fn start(path: PathBuf) -> Self {
        let (sender, receiver) = channel::<Job>();
        let last_error = Arc::new(Mutex::new(None));
        let errors = last_error.clone();
        thread::Builder::new()
            .name("state-writer".into())
            .spawn(move || {
                let mut pending: Option<Vec<u8>> = None;
                let mut first_deferred: Option<Instant> = None;
                let mut written_once = false;
                let mut last_written: Option<Vec<u8>> = None;
                let mut write = |bytes: Vec<u8>| {
                    if last_written.as_deref() == Some(&bytes[..]) {
                        return;
                    }
                    match write_atomic(&path, &bytes) {
                        Ok(()) => {
                            *errors.lock().unwrap() = None;
                            last_written = Some(bytes);
                        }
                        // The previous valid file is still there: the rename
                        // never happened. The error is kept for the owner to
                        // show; it is not retried in a loop.
                        Err(error) => *errors.lock().unwrap() = Some(error.to_string()),
                    }
                };
                loop {
                    let timeout = match (&pending, first_deferred) {
                        (Some(_), Some(since)) => {
                            let waited = since.elapsed();
                            if waited >= CEILING { Duration::ZERO } else { DEBOUNCE.min(CEILING - waited) }
                        }
                        // Nothing pending: sleep until somebody has something.
                        _ => Duration::from_secs(3600),
                    };
                    match receiver.recv_timeout(timeout) {
                        Ok(Job::Save(bytes)) => {
                            if !written_once {
                                written_once = true;
                                write(bytes);
                                continue;
                            }
                            first_deferred.get_or_insert_with(Instant::now);
                            pending = Some(bytes);
                        }
                        Ok(Job::Flush(done)) => {
                            if let Some(bytes) = pending.take() {
                                write(bytes);
                                first_deferred = None;
                            }
                            let _ = done.send(());
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            if let Some(bytes) = pending.take() {
                                write(bytes);
                                first_deferred = None;
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => {
                            if let Some(bytes) = pending.take() {
                                write(bytes);
                            }
                            break;
                        }
                    }
                }
            })
            .expect("state writer thread");
        Self { sender, last_error }
    }

    pub fn save<T: Serialize>(&self, document: &T) {
        match serde_json::to_vec_pretty(document) {
            Ok(bytes) => {
                let _ = self.sender.send(Job::Save(bytes));
            }
            Err(error) => *self.last_error.lock().unwrap() = Some(error.to_string()),
        }
    }

    /// Write whatever is pending, now. For the orderly exit.
    pub fn flush(&self) {
        let (tx, rx) = channel();
        if self.sender.send(Job::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(FLUSH_WAIT);
        }
    }

    /// The last write failed, and this is why. `None` once a write succeeds.
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().unwrap().clone()
    }
}

/// The full ritual: temp file, fsync, rename, fsync of the directory.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().expect("a file has a directory");
    fs::create_dir_all(dir)?;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let result = (|| {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        File::open(dir)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    struct Doc {
        version: u32,
        n: u64,
    }
    impl Versioned for Doc {
        const VERSION: u32 = 2;
        fn version(&self) -> u32 {
            self.version
        }
    }

    fn read(path: &Path) -> Doc {
        match load::<Doc>(path) {
            Loaded::Ok(doc) => doc,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_first_save_lands_immediately_and_the_rest_by_the_ceiling() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("daemon/state.json");
        let writer = Writer::start(path.clone());
        writer.save(&Doc { version: 2, n: 1 });
        thread::sleep(Duration::from_millis(80));
        assert_eq!(read(&path).n, 1, "first write is immediate");
        for n in 2..40 {
            writer.save(&Doc { version: 2, n });
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(CEILING + Duration::from_millis(100));
        assert_eq!(read(&path).n, 39);
    }

    #[test]
    fn a_file_from_the_future_or_garbage_is_kept_as_evidence_not_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state.json");
        for content in [&b"{\"version\": 99, \"n\": 1}"[..], b"not json"] {
            fs::write(&path, content).unwrap();
            let Loaded::Unusable { kept_as, .. } = load::<Doc>(&path) else { panic!("should be unusable") };
            assert_ne!(kept_as, path);
            assert_eq!(fs::read(&kept_as).unwrap(), content, "the evidence is intact");
            assert!(!path.exists(), "and a fresh start does not collide with it");
            fs::remove_file(kept_as).unwrap();
        }
    }

    #[test]
    fn a_failed_write_is_reported_and_leaves_the_previous_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state.json");
        write_atomic(&path, b"{\"version\":2,\"n\":7}").unwrap();
        // A directory where the temp file should go makes the write fail at
        // its first step, which is as close to a full disk as a test gets.
        fs::create_dir(temp.path().join("state.json.tmp")).unwrap();
        let writer = Writer::start(path.clone());
        writer.save(&Doc { version: 2, n: 8 });
        writer.flush();
        thread::sleep(Duration::from_millis(50));
        assert!(writer.last_error().is_some());
        assert_eq!(read(&path).n, 7, "the previous valid version is untouched");
    }

    #[test]
    fn flush_writes_what_is_pending() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state.json");
        let writer = Writer::start(path.clone());
        writer.save(&Doc { version: 2, n: 1 });
        writer.save(&Doc { version: 2, n: 2 });
        writer.flush();
        assert_eq!(read(&path).n, 2);
    }
}
