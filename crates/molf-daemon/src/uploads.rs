use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const MAX_UPLOAD_BYTES: usize = 20 << 20;
const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 3600);

pub fn store(dir: &Path, data: &[u8], extension: &str, now: SystemTime) -> io::Result<PathBuf> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    prune(dir, now);
    let extension = clean_extension(extension);
    let stamp = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    for attempt in 0u32.. {
        let path = dir.join(format!("{stamp}-{attempt}.{extension}"));
        match fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
            Ok(mut file) => {
                file.write_all(data)?;
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

fn prune(dir: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|modified| now.duration_since(modified).is_ok_and(|age| age > KEPT_FOR));
        if stale {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn clean_extension(extension: &str) -> String {
    let extension = extension.trim_start_matches('.').to_ascii_lowercase();
    let plain = !extension.is_empty() && extension.len() <= 8 && extension.chars().all(|c| c.is_ascii_alphanumeric());
    if plain { extension } else { "bin".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_bytes_under_a_fresh_name_with_a_clean_extension() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let first = store(dir.path(), b"one", ".PNG", now).unwrap();
        let second = store(dir.path(), b"two", "../x y", now).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.extension().unwrap(), "png");
        assert_eq!(second.extension().unwrap(), "bin");
        assert_eq!(second.parent().unwrap(), dir.path());
        assert_eq!(fs::read(&first).unwrap(), b"one");
    }

    #[test]
    fn forgets_what_is_older_than_a_week() {
        let dir = tempfile::tempdir().unwrap();
        let old = store(dir.path(), b"old", "jpg", SystemTime::now()).unwrap();
        let later = SystemTime::now() + KEPT_FOR + Duration::from_secs(60);
        let fresh = store(dir.path(), b"new", "jpg", later).unwrap();
        assert!(!old.exists());
        assert!(fresh.exists());
    }
}
