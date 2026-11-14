//! The folder the sessions lie in: `sessions/<id>/record.json` and
//! `sessions/<id>/output.bin`, and `sessions/key` the output is sealed
//! with, beside `windows.json` in the daemon's state folder.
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
/// Not hex, so never taken for a session's folder by [`Store::ids`].
const KEY: &str = "key";

/// Tells temporaries of one process apart; the pid does the same across
/// processes.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A session as [`Store::scan`] found it: its record read, its output not
/// yet opened.
#[derive(Debug)]
pub struct OnDisk {
    pub record: Record,
    sealed: Option<Vec<u8>>,
}

impl OnDisk {
    /// Whether there is output to open: only then is the key read, or
    /// made.
    pub fn has_output(&self) -> bool {
        self.sealed.is_some()
    }
}

/// A session found on disk at the daemon's start, its output opened.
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
    /// There is a file, but no key to open it — the key file did not
    /// read: it stays on disk, untouched, for a start when it does.
    Kept,
    Read(Output),
    /// It did not open with the key — another key, another
    /// session's file, a changed byte, another format. Deleted, alone; the
    /// session comes back without history.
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

    /// The key output is sealed with: the one in `sessions/key`, or a new
    /// one written there when there is none or what is there is not a key
    /// — a file cut by a power cut, one written by hand. Output sealed
    /// under a key that is gone no longer opens and is dropped when read:
    /// losing it beats keeping it unreadable for good. Any other error — no
    /// permission, a disk that does not read — is the caller's, and
    /// nothing is replaced.
    pub fn key(&self) -> io::Result<Key> {
        let path = self.root.join(KEY);
        match fs::read(&path) {
            Ok(bytes) => match Key::from_bytes(&bytes) {
                Some(key) => return Ok(key),
                None => tracing::warn!("restore: {} is not a key; a new one replaces it", path.display()),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let key = Key::generate().ok_or_else(|| io::Error::other("the system's random source failed"))?;
        private_dir(&self.root)?;
        replace_in(&self.root, KEY, key.as_bytes())?;
        tracing::info!("restore: a new key for the output on disk");
        Ok(key)
    }

    pub fn write_record(&self, record: &Record) -> io::Result<()> {
        let text = serde_json::to_vec_pretty(record).map_err(io::Error::other)?;
        self.replace(record.id, RECORD, &text)
    }

    /// Sealed with `key` — [`key`](Self::key).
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

    /// Every session's output and the key, the records left
    /// (`sessions.keep_output: false`): with nothing sealed there is
    /// nothing to keep a key for, and turning output on again makes a new
    /// one. A file already gone is not an error.
    pub fn delete_outputs(&self) -> io::Result<()> {
        let mut result = Ok(());
        let files = self.ids().into_iter().map(|id| self.dir(id).join(OUTPUT)).chain([self.root.join(KEY)]);
        for file in files {
            match fs::remove_file(file) {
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

    /// Every session on disk, in the order of the list, its output read but
    /// not opened. Called once, at the daemon's start, before anything is
    /// written: a temporary left by a write that never got to its rename is
    /// removed (the old file it was to replace is still there), and what
    /// this build cannot read — a record of another version, one that does
    /// not parse, a folder without a record — is deleted with its folder
    /// (D209: nothing is kept for another build to read).
    pub fn scan(&self) -> Vec<OnDisk> {
        remove_temporaries(&self.root);
        let mut found = Vec::new();
        for id in self.ids() {
            let dir = self.dir(id);
            remove_temporaries(&dir);
            let record = match fs::read(dir.join(RECORD)) {
                Ok(text) => serde_json::from_slice::<Record>(&text).map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let record = match record {
                Ok(record) if record.version == RECORD_VERSION && record.id == id => record,
                Ok(record) => {
                    self.drop_unreadable(id, &format!("version {} for {:x}", record.version, record.id));
                    continue;
                }
                Err(error) => {
                    self.drop_unreadable(id, &error);
                    continue;
                }
            };
            let sealed = match fs::read(dir.join(OUTPUT)) {
                Ok(sealed) => Some(sealed),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => {
                    // Not readable now — a file an antivirus holds — is not
                    // unreadable for good: it stays, and the session comes
                    // back without it this time.
                    tracing::warn!(session = %format!("{id:x}"), "restore: the output does not read: {error}");
                    None
                }
            };
            found.push(OnDisk { record, sealed });
        }
        found.sort_by_key(|on_disk| on_disk.record.order);
        found
    }

    fn drop_unreadable(&self, id: u64, why: &str) {
        tracing::warn!(session = %format!("{id:x}"), "restore: the record is not this build's ({why}); deleted");
        if let Err(error) = self.delete(id) {
            tracing::warn!(session = %format!("{id:x}"), "restore: the unreadable record stays: {error}");
        }
    }

    /// The session's output opened with `key` — or kept unopened without
    /// one, for a start when the key file reads. A file that does not open
    /// with it is deleted, alone.
    pub fn open(&self, on_disk: OnDisk, key: Option<&Key>) -> Saved {
        let OnDisk { record, sealed } = on_disk;
        let id = record.id;
        let output = match (sealed, key) {
            (None, _) => OutputState::None,
            (Some(_), None) => OutputState::Kept,
            (Some(sealed), Some(key)) => match seal::open(key, id, &sealed) {
                Ok(output) => OutputState::Read(output),
                Err(error) => {
                    tracing::warn!(session = %format!("{id:x}"), "restore: the output is dropped: it {error}");
                    if let Err(error) = fs::remove_file(self.dir(id).join(OUTPUT))
                        && error.kind() != io::ErrorKind::NotFound
                    {
                        tracing::warn!(session = %format!("{id:x}"), "restore: the dropped output stays: {error}");
                    }
                    OutputState::Discarded
                }
            },
        };
        Saved { record, output }
    }

    /// [`scan`](Self::scan) and [`open`](Self::open) at once.
    pub fn load(&self, key: Option<&Key>) -> Vec<Saved> {
        self.scan().into_iter().map(|on_disk| self.open(on_disk, key)).collect()
    }

    fn replace(&self, id: u64, name: &str, bytes: &[u8]) -> io::Result<()> {
        private_dir(&self.root)?;
        let dir = self.dir(id);
        private_dir(&dir)?;
        replace_in(&dir, name, bytes)
    }
}

/// `dir/name` replaced by `bytes`: a temporary, `sync_all`, a rename, and
/// on Unix a sync of the folder.
fn replace_in(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let temporary = dir.join(format!(".{name}.tmp-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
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
    if let Err(error) = File::open(dir).and_then(|dir| dir.sync_all()) {
        tracing::warn!("restore: {} is written, but its folder is not synced: {error}", dir.join(name).display());
    }
    Ok(())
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
                // Made by hand: tightened, not trusted.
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

    /// What this build cannot read goes, whichever file it is: a record of
    /// another version, a record that does not parse, a folder with no
    /// record — the folder; an output of another format — the output alone,
    /// the session coming back without it (D209).
    #[test]
    fn what_this_build_cannot_read_is_deleted() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        store.write_record(&record(1, 0)).unwrap();
        fs::create_dir_all(store.dir(2)).unwrap();
        fs::write(store.dir(2).join(RECORD), b"{\"version\": 99}").unwrap();
        fs::create_dir_all(store.dir(3)).unwrap();
        fs::write(store.dir(3).join(RECORD), serde_json::to_vec(&record(4, 0)).unwrap()).unwrap();
        fs::create_dir_all(store.dir(5)).unwrap();
        fs::write(store.dir(5).join(OUTPUT), b"output without a record").unwrap();
        let mut other_version = record(6, 1);
        other_version.version = RECORD_VERSION + 1;
        store.write_record(&other_version).unwrap();
        store.write_record(&record(7, 2)).unwrap();
        let mut sealed = seal::seal(&key(1), 7, &output("x")).unwrap();
        sealed[4] = seal::FORMAT + 1;
        fs::write(store.dir(7).join(OUTPUT), sealed).unwrap();

        let loaded = store.load(Some(&key(1)));
        assert_eq!(loaded.iter().map(|s| s.record.id).collect::<Vec<_>>(), [1, 7]);
        assert!(matches!(loaded[1].output, OutputState::Discarded));
        let mut left = store.ids();
        left.sort();
        assert_eq!(left, [1, 7]);
        assert!(!store.dir(7).join(OUTPUT).exists());
    }

    /// The key is made once and read back the same; a file that is not a
    /// key is replaced, and output sealed under the key it replaced is
    /// dropped when read rather than kept unreadable. Turning output off
    /// takes the key with it.
    #[test]
    fn the_key_file_is_made_once_and_replaced_only_when_it_is_not_a_key() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        let first = store.key().unwrap();
        assert_eq!(store.key().unwrap(), first, "read back, not made again");
        assert!(store.ids().is_empty(), "the key is not a session");
        store.write_record(&record(1, 0)).unwrap();
        store.write_output(1, &first, &output("sealed")).unwrap();

        fs::write(store.root().join(KEY), b"cut short").unwrap();
        let second = store.key().unwrap();
        assert_ne!(second, first);
        assert!(matches!(read(&store, 1, Some(&second)), OutputState::Discarded));

        store.delete_outputs().unwrap();
        assert!(!store.root().join(KEY).exists());
        assert!(store.dir(1).join(RECORD).is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_key_file_that_does_not_read_is_not_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let store = Store::in_state_dir(temp.path());
        let key = store.key().unwrap();
        let path = store.root().join(KEY);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads it all the same: then there is nothing to see here.
        if fs::read(&path).is_ok() {
            return;
        }
        assert!(store.key().is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(store.key().unwrap(), key, "the same key, once it reads again");
    }
}
