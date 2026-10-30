//! The folder the sessions lie in: `sessions/<id>/record.json` and
//! `sessions/<id>/output.bin`, beside `windows.json` in the daemon's state
//! folder.
//!
//! Every file is replaced the same way: a temporary file in the same
//! folder, `sync_all`, a rename over the old one, and on Unix a sync of the
//! folder. After a power cut there is the old file or the new one, never an
//! empty or a cut one (write-cost.md: without the sync, an empty file is
//! what ext4 can leave). Not `molf_platform::atomic::write`: that one keeps
//! the old file's permissions and follows links into dotfile repositories —
//! right for settings, wrong for output that must be born `0600`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::keys::Key;
use crate::record::{RECORD_VERSION, Record};
use crate::seal::{self, Output};

const RECORD: &str = "record.json";
const OUTPUT: &str = "output.bin";

/// Tells temporaries of one process apart; the pid does the same across
/// processes.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A session found on disk at the daemon's start.
#[derive(Debug)]
pub struct Saved {
    pub record: Record,
    pub output: OutputState,
}

/// What became of a session's output when it was read.
#[derive(Debug)]
pub enum OutputState {
    /// No output was ever written for it.
    None,
    /// There is a file, but no key to open it: it stays on disk, untouched,
    /// for a start when the keyring answers.
    Kept,
    Read(Output),
    /// It did not open with the key — another key, another session's file, a
    /// changed byte. Deleted, alone; the session comes back without history.
    Discarded,
}

#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// `sessions/` in the daemon's state folder (`Dirs::state`).
    pub fn in_state_dir(state: &Path) -> Self {
        Self::at(state.join("sessions"))
    }

    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder of one session: its id in hex, as `SessionId` prints.
    pub fn dir(&self, id: u64) -> PathBuf {
        self.root.join(format!("{id:x}"))
    }

    pub fn write_record(&self, record: &Record) -> io::Result<()> {
        let text = serde_json::to_vec_pretty(record).map_err(io::Error::other)?;
        self.replace(record.id, RECORD, &text)
    }

    pub fn write_output(&self, id: u64, key: &Key, output: &Output) -> io::Result<()> {
        let sealed = seal::seal(key, id, output).map_err(io::Error::other)?;
        self.replace(id, OUTPUT, &sealed)
    }

    /// The session's folder and everything in it, temporaries included. A
    /// folder already gone is not an error.
    pub fn delete(&self, id: u64) -> io::Result<()> {
        match fs::remove_dir_all(self.dir(id)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Every session's output, the records left (`sessions.keep_output:
    /// false`). A file already gone is not an error.
    pub fn delete_outputs(&self) -> io::Result<()> {
        let mut result = Ok(());
        for id in self.ids() {
            match fs::remove_file(self.dir(id).join(OUTPUT)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => result = Err(error),
                _ => {}
            }
        }
        result
    }

    /// Every session (`sessions.restore: false`).
    pub fn delete_all(&self) -> io::Result<()> {
        match fs::remove_dir_all(&self.root) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// The ids that have a folder: taken for new sessions, so a new id can
    /// never land on a session that is waiting to come back (D216 stays:
    /// ids are random).
    pub fn ids(&self) -> Vec<u64> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        entries
            .filter_map(|entry| entry.ok()?.file_name().to_str().and_then(|name| u64::from_str_radix(name, 16).ok()))
            .collect()
    }

    /// Every session on disk, with its output opened by `key` — or kept
    /// unopened when there is none. A record that does not read is left
    /// out (and left alone: a newer build may read it); a temporary left by
    /// a write that never got to its rename is removed, as the old file it
    /// was to replace is still there.
    pub fn load(&self, key: Option<&Key>) -> Vec<Saved> {
        let mut saved = Vec::new();
        for id in self.ids() {
            let dir = self.dir(id);
            remove_temporaries(&dir);
            let record = match fs::read(dir.join(RECORD)) {
                Ok(text) => text,
                Err(error) => {
                    tracing::warn!(session = %format!("{id:x}"), "restore: no record: {error}");
                    continue;
                }
            };
            let record: Record = match serde_json::from_slice(&record) {
                Ok(record) => record,
                Err(error) => {
                    tracing::warn!(session = %format!("{id:x}"), "restore: the record does not read: {error}");
                    continue;
                }
            };
            if record.version != RECORD_VERSION || record.id != id {
                tracing::warn!(
                    session = %format!("{id:x}"),
                    "restore: the record is version {} for {:x}, not ours",
                    record.version,
                    record.id
                );
                continue;
            }
            let output = self.read_output(id, key);
            saved.push(Saved { record, output });
        }
        saved.sort_by_key(|saved| saved.record.order);
        saved
    }

    fn read_output(&self, id: u64, key: Option<&Key>) -> OutputState {
        let path = self.dir(id).join(OUTPUT);
        let file = match fs::read(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return OutputState::None,
            Err(error) => {
                tracing::warn!(session = %format!("{id:x}"), "restore: the output does not read: {error}");
                return OutputState::Kept;
            }
        };
        let Some(key) = key else {
            return OutputState::Kept;
        };
        match seal::open(key, id, &file) {
            Ok(output) => OutputState::Read(output),
            Err(error) => {
                tracing::warn!(session = %format!("{id:x}"), "restore: the output is dropped: it {error}");
                if let Err(error) = fs::remove_file(&path) {
                    tracing::warn!(session = %format!("{id:x}"), "restore: the dropped output stays: {error}");
                }
                OutputState::Discarded
            }
        }
    }

    fn replace(&self, id: u64, name: &str, bytes: &[u8]) -> io::Result<()> {
        private_dir(&self.root)?;
        let dir = self.dir(id);
        private_dir(&dir)?;
        let temporary =
            dir.join(format!(".{name}.tmp-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        let written = (|| {
            let mut file = private_file(&temporary)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            // Replaces the old file on Windows too (`MoveFileExW` with
            // `MOVEFILE_REPLACE_EXISTING`); NTFS journals the rename.
            fs::rename(&temporary, dir.join(name))
        })();
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        // The entry of the rename is data too; until the folder is synced a
        // power cut can bring back the old name. A failure here is not
        // "not written" — every reader already sees the new file.
        #[cfg(unix)]
        if let Err(error) = File::open(&dir).and_then(|dir| dir.sync_all()) {
            tracing::warn!("restore: {} is written, but its folder is not synced: {error}", dir.join(name).display());
        }
        Ok(())
    }
}

fn remove_temporaries(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_str().is_some_and(|name| name.starts_with('.') && name.contains(".tmp-")) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// A folder only its owner can enter. On Windows the state folder is in
/// the person's profile, whose ACL already keeps others out.
fn private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                // Made by an older build or by hand: tightened, not trusted.
                let metadata = fs::metadata(path)?;
                if metadata.permissions().mode() & 0o077 != 0 {
                    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
                }
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // The state folder itself is missing: its parents take the
                // usual mode, only ours is private.
                fs::create_dir_all(path.parent().unwrap_or(path))?;
                private_dir(path)
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(not(unix))]
    fs::create_dir_all(path)
}

fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seal::Mark;

    fn key(byte: u8) -> Key {
        Key::from_bytes(&[byte; 32]).unwrap()
    }

    fn record(id: u64, order: u64) -> Record {
        Record { order, cwd: Some(PathBuf::from("/home/person/project")), written: 1_793_000_000, ..Record::new(id) }
    }

    fn output(text: &str) -> Output {
        Output { history: text.as_bytes().to_vec(), frame: None, marks: vec![Mark { line: 1, time: 5 }] }
    }

    fn read(store: &Store, id: u64, key: Option<&Key>) -> OutputState {
        store.load(key).into_iter().find(|saved| saved.record.id == id).expect("the session is on disk").output
    }

    #[test]
    fn what_is_written_is_loaded_in_order() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        for (id, order) in [(0xa1, 2), (0xb2, 0), (0xc3, 1)] {
            store.write_record(&record(id, order)).unwrap();
        }
        store.write_output(0xb2, &key(1), &output("hello")).unwrap();

        let saved = store.load(Some(&key(1)));
        assert_eq!(saved.iter().map(|s| s.record.id).collect::<Vec<_>>(), [0xb2, 0xc3, 0xa1]);
        assert_eq!(saved[0].record, record(0xb2, 0));
        assert!(matches!(&saved[0].output, OutputState::Read(out) if *out == output("hello")));
        assert!(matches!(saved[1].output, OutputState::None));
        let mut ids = store.ids();
        ids.sort();
        assert_eq!(ids, [0xa1, 0xb2, 0xc3]);
        assert!(temp.path().join("sessions/b2/output.bin").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn folders_and_files_are_the_owners_alone() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        store.write_record(&record(1, 0)).unwrap();
        store.write_output(1, &key(1), &output("x")).unwrap();
        let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(store.root().to_path_buf()), 0o700);
        assert_eq!(mode(store.dir(1)), 0o700);
        assert_eq!(mode(store.dir(1).join(RECORD)), 0o600);
        assert_eq!(mode(store.dir(1).join(OUTPUT)), 0o600);
    }

    #[test]
    fn a_torn_write_leaves_the_old_file_to_read() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        store.write_record(&record(7, 0)).unwrap();
        store.write_output(7, &key(1), &output("old")).unwrap();
        // A write cut before its rename: the temporary is all there is of it.
        fs::write(store.dir(7).join(".output.bin.tmp-999-0"), b"MOLF\x01half a fi").unwrap();
        fs::write(store.dir(7).join(".record.json.tmp-999-1"), b"{\"vers").unwrap();

        assert!(matches!(read(&store, 7, Some(&key(1))), OutputState::Read(out) if out == output("old")));
        let names: Vec<_> = fs::read_dir(store.dir(7)).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 2, "the temporaries are gone: {names:?}");
    }

    #[test]
    fn a_file_that_does_not_open_is_dropped_alone() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        for id in [1, 2, 3, 4] {
            store.write_record(&record(id, id)).unwrap();
            store.write_output(id, &key(1), &output("text")).unwrap();
        }
        // 2: another session's file moved in; 3: a byte changed; 4: sealed
        // with another key.
        fs::copy(store.dir(1).join(OUTPUT), store.dir(2).join(OUTPUT)).unwrap();
        let mut bytes = fs::read(store.dir(3).join(OUTPUT)).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x80;
        fs::write(store.dir(3).join(OUTPUT), bytes).unwrap();
        store.write_output(4, &key(2), &output("text")).unwrap();

        let saved = store.load(Some(&key(1)));
        assert_eq!(saved.len(), 4, "every session comes back");
        assert!(matches!(saved[0].output, OutputState::Read(_)));
        for lost in &saved[1..] {
            assert!(matches!(lost.output, OutputState::Discarded), "{:?}", lost.output);
            assert!(!store.dir(lost.record.id).join(OUTPUT).exists());
            assert!(store.dir(lost.record.id).join(RECORD).exists());
        }
        assert!(store.dir(1).join(OUTPUT).exists());
    }

    #[test]
    fn without_a_key_the_output_stays_on_disk_unopened() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        store.write_record(&record(5, 0)).unwrap();
        store.write_output(5, &key(1), &output("secret")).unwrap();
        let before = fs::read(store.dir(5).join(OUTPUT)).unwrap();

        assert!(matches!(read(&store, 5, None), OutputState::Kept));
        assert_eq!(fs::read(store.dir(5).join(OUTPUT)).unwrap(), before);
        assert!(matches!(read(&store, 5, Some(&key(1))), OutputState::Read(_)), "and opens once the key is there");
    }

    #[test]
    fn a_record_that_is_not_ours_is_left_out_and_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        store.write_record(&record(1, 0)).unwrap();
        fs::create_dir_all(store.dir(2)).unwrap();
        fs::write(store.dir(2).join(RECORD), b"{\"version\": 99}").unwrap();
        fs::create_dir_all(store.dir(3)).unwrap();
        fs::write(store.dir(3).join(RECORD), serde_json::to_vec(&record(4, 0)).unwrap()).unwrap();

        assert_eq!(store.load(None).iter().map(|s| s.record.id).collect::<Vec<_>>(), [1]);
        assert!(store.dir(2).join(RECORD).exists());
    }
}
