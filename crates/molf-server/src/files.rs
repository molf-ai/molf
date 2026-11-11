//! Files sent into sessions (D315): the folder they land in, their names,
//! and how long they stay.
//!
//! The file is the agent's to read by the path pasted for it, so the path
//! is what matters: no space, no character a shell would take for its own,
//! never a name another upload already holds. A file is written beside its
//! name as `.<name>.part` and renamed when all of it is there; the name is
//! held meanwhile by an empty file, so two uploads of `screenshot.png` at
//! once do not end as one.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// How long a sent file stays (D338): long enough for `claude --resume`
/// days later to read it again by its path, short enough that nobody has
/// to clean up after screenshots.
pub const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Longest name kept, in characters, extension included: a path pasted
/// into a prompt is read by a person too. Far under the 255 bytes a file
/// system allows, in any script, with `-NN` and `.part` around it.
const NAME_MAX: usize = 80;

/// Longest tail after the last dot still taken for an extension; a longer
/// one is part of the name, and is shortened with it.
const EXTENSION_MAX: usize = 16;

/// The folder, created private to this user when first needed.
pub struct Folder {
    dir: PathBuf,
}

/// One file on its way: written into the part file, renamed at the end.
/// Dropped before `finish`, it leaves nothing behind — a cancel, a
/// connection that ended, a daemon that stops.
pub struct Upload {
    path: PathBuf,
    part: PathBuf,
    file: Option<File>,
    size: u64,
    written: u64,
}

impl Folder {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Deletes what is older than [`KEEP`], part files of uploads a crash
    /// interrupted among them. Called at the start and before each upload,
    /// so the folder never needs a timer of its own.
    pub fn sweep(&self, now: SystemTime) {
        let Ok(entries) = fs::read_dir(&self.dir) else { return };
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .is_ok_and(|modified| now.duration_since(modified).is_ok_and(|age| age > KEEP));
            if old && let Err(error) = fs::remove_file(entry.path()) {
                tracing::warn!(path = %entry.path().display(), "old sent file not removed: {error}");
            }
        }
    }

    /// What uploads of an earlier run left: a daemon that crashed or was
    /// killed never dropped them. Only at the start: the master starts one
    /// worker after the last has ended (D312), so no other daemon writes
    /// here, and no client of this one has begun yet. A part file goes with
    /// its name's empty placeholder; a name that has content is a file that
    /// did arrive.
    pub fn recover(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else { return };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str().and_then(|n| n.strip_prefix('.')?.strip_suffix(".part")) else {
                continue;
            };
            let placeholder = self.dir.join(name);
            if fs::metadata(&placeholder).is_ok_and(|metadata| metadata.len() == 0) {
                let _ = fs::remove_file(&placeholder);
            }
            if let Err(error) = fs::remove_file(entry.path()) {
                tracing::warn!(path = %entry.path().display(), "unfinished upload not removed: {error}");
            }
        }
    }

    /// A new file for `name`, `size` bytes long: its path is final from
    /// here on.
    pub fn begin(&self, name: &str, size: u64) -> io::Result<Upload> {
        self.create_dir()?;
        let safe = safe_name(name);
        let (stem, extension) = split(&safe);
        for n in 1u32.. {
            let candidate = match n {
                1 => safe.clone(),
                n => format!("{stem}-{n}{extension}"),
            };
            let path = self.dir.join(&candidate);
            // The empty file holds the name until the rename: `create_new`
            // is the one check that cannot race another upload.
            match private(OpenOptions::new().write(true).create_new(true)).open(&path) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
            let part = self.dir.join(format!(".{candidate}.part"));
            let file = private(OpenOptions::new().write(true).create(true).truncate(true)).open(&part);
            return match file {
                Ok(file) => Ok(Upload { path, part, file: Some(file), size, written: 0 }),
                Err(error) => {
                    let _ = fs::remove_file(&path);
                    Err(error)
                }
            };
        }
        unreachable!("a free name among four billion")
    }

    #[cfg(unix)]
    fn create_dir(&self) -> io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.dir)
    }

    #[cfg(windows)]
    fn create_dir(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)
    }
}

/// Only the person reads what they sent: a screenshot shows whatever was
/// on the screen.
fn private(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600)
    }
    #[cfg(windows)]
    options
}

impl Upload {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The next piece. It must start where the last one ended and stay
    /// within the size said at the start: a sender that skips or repeats
    /// a piece is broken, and the file would be too.
    pub fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), String> {
        if offset != self.written {
            return Err(format!("a piece at {offset}, where {} was expected", self.written));
        }
        if self.written + data.len() as u64 > self.size {
            return Err(format!("more than the {} bytes announced", self.size));
        }
        let file = self.file.as_mut().ok_or("the upload is over")?;
        file.write_all(data).map_err(|error| error.to_string())?;
        self.written += data.len() as u64;
        Ok(())
    }

    /// All of it came: the part file takes the name. Consumes the upload
    /// either way; a failure leaves nothing.
    pub fn finish(mut self) -> Result<PathBuf, String> {
        if self.written != self.size {
            return Err(format!("{} of {} bytes came", self.written, self.size));
        }
        let file = self.file.take().ok_or("the upload is over")?;
        file.sync_all().map_err(|error| error.to_string())?;
        drop(file);
        fs::rename(&self.part, &self.path).map_err(|error| error.to_string())?;
        Ok(std::mem::take(&mut self.path))
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        // `finish` took the path: the file is the person's now.
        if self.path.as_os_str().is_empty() {
            return;
        }
        self.file = None;
        let _ = fs::remove_file(&self.part);
        let _ = fs::remove_file(&self.path);
    }
}

/// `name` as a file name nobody has to quote: the last part of whatever
/// path it came with, every character but letters, digits and `._+-` made
/// `-`, no leading dot (hidden, or `..`) or dash (an option to a program),
/// and not longer than [`NAME_MAX`]. What remains of nothing is `file`.
pub fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let mut safe = String::new();
    for c in base.chars() {
        let c = if c.is_alphanumeric() || matches!(c, '.' | '_' | '+' | '-') { c } else { '-' };
        // One dash for a run of them: `my  shot (2).png` is `my-shot-2.png`
        // rather than a row of dashes.
        if c == '-' && safe.ends_with('-') {
            continue;
        }
        safe.push(c);
    }
    let safe = safe.trim_start_matches(['.', '-']);
    let (stem, extension) = split(safe);
    let stem = stem.trim_end_matches('-');
    // Shortened from the stem's end: the extension is what tells an agent
    // that the file is a picture.
    let room = NAME_MAX.saturating_sub(extension.chars().count());
    let stem: String = stem.chars().take(room).collect();
    match (stem.is_empty(), extension.is_empty()) {
        (true, true) => "file".to_string(),
        (true, false) => format!("file{extension}"),
        (false, _) => format!("{stem}{extension}"),
    }
}

/// `shot.png` as `shot` and `.png`; a name without a dot after its first
/// character, or with a tail longer than [`EXTENSION_MAX`], has no
/// extension.
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && name[dot..].chars().count() <= EXTENSION_MAX => name.split_at(dot),
        _ => (name, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_need_no_quotes() {
        assert_eq!(safe_name("screenshot.png"), "screenshot.png");
        assert_eq!(safe_name("Screenshot 2026-11-07 at 10.12.03.png"), "Screenshot-2026-11-07-at-10.12.03.png");
        assert_eq!(safe_name("my  shot (2).png"), "my-shot-2.png");
        assert_eq!(safe_name("/home/ada/../etc/passwd"), "passwd");
        assert_eq!(safe_name("C:\\Users\\ada\\shot.png"), "shot.png");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(safe_name(".bashrc"), "bashrc");
        assert_eq!(safe_name("-rf"), "rf");
        assert_eq!(safe_name("$(rm -rf ~);.png"), "rm-rf.png");
        assert_eq!(safe_name("знімок екрана.png"), "знімок-екрана.png", "letters are letters in any script");
        assert_eq!(safe_name(""), "file");
        assert_eq!(safe_name("     .png"), "png", "a leading dot hides a file; it goes");
        let long = format!("{}.png", "a".repeat(200));
        assert_eq!(safe_name(&long), format!("{}.png", "a".repeat(NAME_MAX - 4)));
        let tail = format!("a.{}", "b".repeat(300));
        assert_eq!(safe_name(&tail).chars().count(), NAME_MAX, "a tail that long is no extension");
    }

    #[test]
    fn a_name_taken_gets_a_number_before_its_extension() {
        let temp = tempfile::tempdir().unwrap();
        let folder = Folder::new(temp.path().join("files"));
        let first = folder.begin("shot.png", 0).unwrap();
        let second = folder.begin("shot.png", 0).unwrap();
        let third = folder.begin("shot.png", 0).unwrap();
        let names: Vec<_> =
            [&first, &second, &third].iter().map(|u| u.path().file_name().unwrap().to_owned()).collect();
        assert_eq!(names, ["shot.png", "shot-2.png", "shot-3.png"]);
        first.finish().unwrap();
        drop(second);
        assert!(!temp.path().join("files/shot-2.png").exists(), "a dropped upload gives its name back");
        assert_eq!(folder.begin("shot.png", 0).unwrap().path().file_name().unwrap(), "shot-2.png");
    }

    #[test]
    fn a_file_appears_whole_or_not_at_all() {
        let temp = tempfile::tempdir().unwrap();
        let folder = Folder::new(temp.path().join("files"));
        let mut upload = folder.begin("log.txt", 6).unwrap();
        upload.write(0, b"abc").unwrap();
        assert!(upload.write(0, b"abc").is_err(), "a repeated piece");
        assert!(upload.write(3, b"defg").is_err(), "beyond the size");
        upload.write(3, b"def").unwrap();
        let path = upload.finish().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"abcdef");
        let left: Vec<_> = fs::read_dir(temp.path().join("files")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["log.txt"], "no part file stays behind");

        let mut short = folder.begin("short.txt", 6).unwrap();
        short.write(0, b"abc").unwrap();
        assert!(short.finish().is_err());
        assert!(!temp.path().join("files/short.txt").exists());
        assert!(!temp.path().join("files/.short.txt.part").exists());
    }

    #[test]
    fn what_a_crash_left_goes_at_the_start() {
        let temp = tempfile::tempdir().unwrap();
        let folder = Folder::new(temp.path().join("files"));
        let done = folder.begin("done.png", 1).map(|mut u| (u.write(0, b"x"), u.finish())).unwrap().1.unwrap();
        let mut cut = folder.begin("cut.png", 2).unwrap();
        cut.write(0, b"x").unwrap();
        // A crash: no drop, nothing deleted.
        std::mem::forget(cut);
        folder.recover();
        let left: Vec<_> = fs::read_dir(temp.path().join("files")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [done.file_name().unwrap()]);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_person_reads_them() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let folder = Folder::new(temp.path().join("files"));
        let path = folder.begin("shot.png", 0).unwrap().finish().unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(temp.path().join("files")).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn a_sweep_takes_only_what_is_older_than_a_week() {
        let temp = tempfile::tempdir().unwrap();
        let folder = Folder::new(temp.path().join("files"));
        let path = folder.begin("shot.png", 0).unwrap().finish().unwrap();
        folder.sweep(SystemTime::now() + KEEP - Duration::from_secs(60));
        assert!(path.exists(), "six days and some");
        folder.sweep(SystemTime::now() + KEEP + Duration::from_secs(60));
        assert!(!path.exists(), "a week and a minute");
        Folder::new(temp.path().join("never")).sweep(SystemTime::now());
    }
}
