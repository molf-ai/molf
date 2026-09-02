//! The state snapshot: what survives `kill -9`.
//!
//! The shape is D7's: one JSON document, written whole by a background thread
//! behind a debounce with a ceiling, first write immediate, temp + fsync +
//! rename + directory fsync. Terminal screens are the engine's own snapshots,
//! one file per session, written on their own slower cadence — they are large
//! and change on every byte of output.

use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{RecvTimeoutError, Sender, channel},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{TabId, WindowId};

/// 3: sessions carry a home project and the three rungs of their name.
/// 4: projects are bookmarks a person made (D22) — the list is what they
/// registered, a session's home may be absent, and `pinned` means nothing.
/// A file from 3 still loads: only its pinned projects are taken, the rest
/// were folders sessions happened to open in.
pub const VERSION: u32 = 4;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub windows: Vec<WindowState>,
    #[serde(default)]
    pub sessions: Vec<SessionState>,
    #[serde(default)]
    pub projects: Vec<ProjectState>,
    #[serde(default)]
    pub next_tab: u64,
    #[serde(default)]
    pub next_window: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub id: WindowId,
    /// x, y, width, height in logical pixels.
    pub bounds: [f32; 4],
    /// The dock's own layout dump (gpui-component's `DockAreaState`), kept
    /// opaque here: the model does not own the layout any more, the dock does.
    #[serde(default)]
    pub dock: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    pub tab: TabId,
    /// The window that shows the session, or showed it last.
    #[serde(default = "first_window")]
    pub window: WindowId,
    /// Whether a dock shows it. A closed tab (D23) is a running session
    /// that no window shows; it comes back closed.
    #[serde(default = "yes")]
    pub shown: bool,
    pub cwd: PathBuf,
    /// The home project's root. Absent in a version-2 file: derived from
    /// `cwd` on load.
    #[serde(default)]
    pub home: Option<PathBuf>,
    /// The terminal's live title at the time of the write. Kept for the
    /// tooltip until the restored shell sets a new one.
    #[serde(default)]
    pub title: String,
    /// The three rungs of the name ladder, so a restart keeps the name a
    /// person typed and the one the first prompt gave.
    #[serde(default)]
    pub default_name: Option<String>,
    #[serde(default)]
    pub prompt_name: Option<String>,
    #[serde(default)]
    pub user_name: Option<String>,
    /// Name of the engine snapshot file under `sessions/`, if one was written.
    #[serde(default)]
    pub screen: Option<String>,
}

fn first_window() -> WindowId {
    WindowId(1)
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectState {
    pub root: PathBuf,
    /// A name the person typed; absent means the folder's name.
    #[serde(default)]
    pub name: Option<String>,
    /// Version 3 only: which of the automatic projects the person kept.
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub color: u8,
    #[serde(default)]
    pub last_agent: Option<String>,
}

/// What the interface pays per change: a clone and a channel send.
pub struct Writer {
    sender: Sender<Job>,
    dir: PathBuf,
}

enum Job {
    State(Snapshot),
    Screen { name: String, bytes: Vec<u8> },
    /// The bytes are produced on the writer thread: encoding a long history
    /// costs milliseconds, and the interface should not pay them.
    ScreenLazy { name: String, encode: Box<dyn FnOnce() -> Vec<u8> + Send> },
    Flush(Sender<()>),
}

impl Writer {
    pub fn start(dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(dir.join("sessions"));
        let (sender, receiver) = channel::<Job>();
        let thread_dir = dir.clone();
        thread::Builder::new()
            .name("state-writer".into())
            .spawn(move || {
                let debounce = Duration::from_millis(200);
                // The ceiling is the loss window (measured in research/state):
                // 300 ms lost at most, and no run without a file at all.
                let ceiling = Duration::from_millis(300);
                let mut pending: Option<Snapshot> = None;
                let mut first_deferred: Option<Instant> = None;
                let mut written_once = false;
                loop {
                    let timeout = match (&pending, first_deferred) {
                        (Some(_), Some(since)) => {
                            let waited = since.elapsed();
                            if waited >= ceiling { Duration::ZERO } else { debounce.min(ceiling - waited) }
                        }
                        _ => Duration::from_secs(3600),
                    };
                    match receiver.recv_timeout(timeout) {
                        Ok(Job::State(state)) => {
                            if !written_once {
                                let _ = write_state(&thread_dir, &state);
                                written_once = true;
                                continue;
                            }
                            first_deferred.get_or_insert_with(Instant::now);
                            pending = Some(state);
                        }
                        Ok(Job::Screen { name, bytes }) => {
                            let _ = write_atomic(&thread_dir.join("sessions").join(name), &bytes);
                        }
                        Ok(Job::ScreenLazy { name, encode }) => {
                            let bytes = encode();
                            let _ = write_atomic(&thread_dir.join("sessions").join(name), &bytes);
                        }
                        Ok(Job::Flush(done)) => {
                            if let Some(state) = pending.take() {
                                let _ = write_state(&thread_dir, &state);
                                first_deferred = None;
                            }
                            let _ = done.send(());
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            if let Some(state) = pending.take() {
                                let _ = write_state(&thread_dir, &state);
                                first_deferred = None;
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .expect("state writer thread");
        Self { sender, dir }
    }

    pub fn save(&self, snapshot: Snapshot) {
        let _ = self.sender.send(Job::State(snapshot));
    }

    pub fn save_screen(&self, name: &str, bytes: Vec<u8>) {
        let _ = self.sender.send(Job::Screen { name: name.to_string(), bytes });
    }

    pub fn save_screen_with(&self, name: &str, encode: impl FnOnce() -> Vec<u8> + Send + 'static) {
        let _ = self.sender.send(Job::ScreenLazy { name: name.to_string(), encode: Box::new(encode) });
    }

    /// Write whatever is pending, now. For the orderly exit.
    pub fn flush(&self) {
        let (tx, rx) = channel();
        if self.sender.send(Job::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

pub fn load(dir: &Path) -> Option<Snapshot> {
    let bytes = fs::read(dir.join("state.json")).ok()?;
    match serde_json::from_slice::<Snapshot>(&bytes) {
        Ok(snapshot) if snapshot.version <= VERSION => Some(snapshot),
        // A file from a future version or a broken one loses nothing but
        // itself: the application starts fresh and the file is overwritten.
        _ => None,
    }
}

pub fn load_screen(dir: &Path, name: &str) -> Option<Vec<u8>> {
    fs::read(dir.join("sessions").join(name)).ok()
}

pub fn remove_screen(dir: &Path, name: &str) {
    let _ = fs::remove_file(dir.join("sessions").join(name));
}

fn write_state(dir: &Path, state: &Snapshot) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(state)?;
    write_atomic(&dir.join("state.json"), &bytes)
}

/// The full ritual: temp file, fsync, rename, fsync of the directory.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().expect("a file has a directory");
    let tmp = path.with_extension("tmp");
    let mut file = File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)?;
    File::open(dir)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_save_lands_immediately_and_the_rest_by_the_ceiling() {
        let temp = tempfile::tempdir().unwrap();
        let writer = Writer::start(temp.path().to_path_buf());
        writer.save(Snapshot { version: VERSION, next_tab: 1, ..Default::default() });
        thread::sleep(Duration::from_millis(50));
        assert_eq!(load(temp.path()).unwrap().next_tab, 1, "first write is immediate");

        for i in 2..40 {
            writer.save(Snapshot { version: VERSION, next_tab: i, ..Default::default() });
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(350));
        assert_eq!(load(temp.path()).unwrap().next_tab, 39);
    }

    #[test]
    fn a_file_from_the_future_or_garbage_is_ignored() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("state.json"), b"{\"version\": 99}").unwrap();
        assert!(load(temp.path()).is_none());
        fs::write(temp.path().join("state.json"), b"not json").unwrap();
        assert!(load(temp.path()).is_none());
    }

    #[test]
    fn screens_are_written_beside_the_state() {
        let temp = tempfile::tempdir().unwrap();
        let writer = Writer::start(temp.path().to_path_buf());
        writer.save_screen("7.snap", vec![1, 2, 3]);
        writer.flush();
        assert_eq!(load_screen(temp.path(), "7.snap"), Some(vec![1, 2, 3]));
    }
}
