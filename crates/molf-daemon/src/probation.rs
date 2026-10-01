use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use molf_platform::Dirs;

pub const TRIES: u32 = 3;
pub const PROVEN_AFTER: Duration = Duration::from_secs(30);
pub const ROLLED_BACK: &str = "MOLF_ROLLED_BACK";

pub struct Probation {
    file: PathBuf,
    last_good: PathBuf,
    exe: PathBuf,
    me: String,
}

pub enum Verdict {
    Serve(Probation),
    RollBack(PathBuf),
}

pub fn identity(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    Some(format!("{}:{}:{}:{}", meta.dev(), meta.ino(), meta.size(), meta.mtime()))
}

pub fn enter(dirs: &Dirs) -> Verdict {
    let exe = std::env::current_exe().unwrap_or_default();
    let me = identity(&exe).unwrap_or_default();
    let probation = Probation {
        file: dirs.state.join("probation"),
        last_good: dirs.state.join("last-good").join("molf"),
        exe,
        me,
    };
    let unclean = probation.read();
    if unclean >= TRIES
        && std::env::var_os(ROLLED_BACK).is_none()
        && probation.last_good.exists()
        && probation.kept_from().is_some_and(|source| source != probation.me)
    {
        return Verdict::RollBack(probation.last_good);
    }
    probation.write(unclean + 1);
    Verdict::Serve(probation)
}

impl Probation {
    fn read(&self) -> u32 {
        let text = std::fs::read_to_string(&self.file).unwrap_or_default();
        let mut lines = text.lines();
        match (lines.next(), lines.next().and_then(|count| count.parse().ok())) {
            (Some(who), Some(count)) if who == self.me => count,
            _ => 0,
        }
    }

    fn write(&self, unclean: u32) {
        let temp = self.file.with_extension("new");
        if std::fs::write(&temp, format!("{}\n{unclean}\n", self.me)).is_ok() {
            let _ = std::fs::rename(&temp, &self.file);
        }
    }

    fn source(&self) -> PathBuf {
        self.last_good.with_file_name("source")
    }

    fn kept_from(&self) -> Option<String> {
        std::fs::read_to_string(self.source()).ok().map(|text| text.trim().to_string())
    }

    pub fn passed(&self) {
        self.write(0);
        if self.kept_from().is_some_and(|source| source == self.me) {
            return;
        }
        let Some(folder) = self.last_good.parent() else { return };
        let temp = folder.join("molf.new");
        let copied = std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::copy(&self.exe, &temp))
            .and_then(|_| std::fs::rename(&temp, &self.last_good))
            .and_then(|()| std::fs::write(self.source(), &self.me));
        match copied {
            Ok(()) => tracing::info!(last_good = %self.last_good.display(), "this binary is the one to fall back to"),
            Err(error) => tracing::warn!("no fallback binary kept: {error}"),
        }
    }

    pub fn left_in_order(&self) {
        self.write(0);
    }
}
