//! Where a session is (T14): what the shell reported, what the kernel says,
//! and which of the two is believed. Pure: the reading of `/proc`, the timer
//! and the canonicalising are the hub's, the rules are here.

use std::path::{Path, PathBuf};

/// Where the folder was last learned from. A shell that has reported its
/// folder itself is never second-guessed by polling `/proc` — until a
/// restart, when the new shell may have no integration at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Source {
    #[default]
    Launch,
    Shell,
    Proc,
}

#[derive(Debug, Default)]
pub struct CwdTrack {
    cwd: PathBuf,
    source: Source,
    /// A folder the shell reported that has not yet stayed put for the
    /// settle time, and the number of the report: a later report makes an
    /// earlier timer a no-op.
    pending: Option<PathBuf>,
    generation: u64,
    /// What `/proc` said last time; two equal readings in a row are accepted.
    proc_candidate: Option<PathBuf>,
}

/// What one look at the kernel's idea of the folder amounted to.
#[derive(Debug, PartialEq, Eq)]
pub enum ProcReading {
    /// Read twice the same: this is where the shell is.
    Accepted(PathBuf),
    /// Read once; one more look decides.
    Again,
    Nothing,
}

impl CwdTrack {
    pub fn new(cwd: PathBuf) -> Self {
        Self { cwd, ..Default::default() }
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// A new process starts in `cwd`. What was learned about the old one's
    /// folder, and from where, goes with it.
    pub fn restart(&mut self, cwd: PathBuf) {
        // The report number keeps counting: a timer of the old shell's must
        // not match a report of the new one's.
        *self = Self { generation: self.generation, ..Self::new(cwd) };
    }

    /// The shell said where it is (OSC 7). Returns the number of this report,
    /// for [`settled`](Self::settled) once the settle time has passed.
    pub fn reported(&mut self, path: PathBuf) -> u64 {
        self.source = Source::Shell;
        self.pending = Some(path);
        self.generation += 1;
        self.generation
    }

    /// The folder of report `generation`, if no later report came since.
    pub fn settled(&mut self, generation: u64) -> Option<PathBuf> {
        if self.generation == generation { self.pending.take() } else { None }
    }

    /// Whether `/proc` is worth a look even without new output: a first
    /// reading waits for its second.
    pub fn awaits_proc(&self) -> bool {
        self.proc_candidate.is_some()
    }

    /// A shell that reports its folder itself is believed over the kernel.
    pub fn believes_shell(&self) -> bool {
        self.source == Source::Shell
    }

    /// One look at the kernel's idea of the folder. `None` when no shell is
    /// in the foreground: then the kernel's folder is some program's, not
    /// the person's `cd`.
    pub fn proc_read(&mut self, read: Option<PathBuf>) -> ProcReading {
        let Some(read) = read else {
            self.proc_candidate = None;
            return ProcReading::Nothing;
        };
        if self.proc_candidate.as_ref() == Some(&read) {
            self.proc_candidate = None;
            self.source = Source::Proc;
            ProcReading::Accepted(read)
        } else {
            self.proc_candidate = Some(read);
            ProcReading::Again
        }
    }

    /// Returns whether the folder moved.
    pub fn set(&mut self, cwd: PathBuf) -> bool {
        if self.cwd == cwd {
            return false;
        }
        self.cwd = cwd;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_report_makes_an_earlier_timer_a_no_op() {
        let mut track = CwdTrack::new("/a".into());
        let first = track.reported("/b".into());
        let second = track.reported("/c".into());
        assert_eq!(track.settled(first), None);
        assert_eq!(track.settled(second), Some("/c".into()));
        assert_eq!(track.settled(second), None, "taken once");
    }

    #[test]
    fn the_kernel_is_believed_on_its_second_equal_reading() {
        let mut track = CwdTrack::new("/a".into());
        assert_eq!(track.proc_read(Some("/b".into())), ProcReading::Again);
        assert!(track.awaits_proc());
        assert_eq!(track.proc_read(Some("/c".into())), ProcReading::Again, "a different reading starts over");
        assert_eq!(track.proc_read(Some("/c".into())), ProcReading::Accepted("/c".into()));
        assert!(!track.awaits_proc());
        assert_eq!(track.proc_read(Some("/d".into())), ProcReading::Again);
        assert_eq!(track.proc_read(None), ProcReading::Nothing, "no shell in front: the reading is dropped");
        assert!(!track.awaits_proc());
    }

    #[test]
    fn a_reporting_shell_is_believed_until_a_restart() {
        let mut track = CwdTrack::new("/a".into());
        track.reported("/b".into());
        assert!(track.believes_shell());
        track.restart("/c".into());
        assert!(!track.believes_shell());
        assert_eq!(track.cwd(), Path::new("/c"));
        assert!(track.set("/d".into()));
        assert!(!track.set("/d".into()));
    }
}
