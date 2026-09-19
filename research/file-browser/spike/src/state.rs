//! Metadata only. The writer has one replaceable pending snapshot, never a queue.
use crate::wire::PathBytes;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

pub const SAVE_DEBOUNCE: Duration = Duration::from_millis(100);
pub const SAVE_CEILING: Duration = Duration::from_millis(300);
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedDocument {
    pub id: u64,
    pub root: PathBytes,
    pub path: PathBytes,
    pub scroll: [f32; 2],
}
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedWorkspace {
    pub version: u32,
    pub root: PathBytes,
    pub expanded: Vec<PathBytes>,
    pub documents: Vec<SavedDocument>,
    pub dock: serde_json::Value,
    pub files_visible: bool,
}
pub fn load(path: &Path) -> Result<Option<SavedWorkspace>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let state: SavedWorkspace = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if state.version != 1 {
        return Err(format!("unsupported state version {}", state.version));
    }
    Ok(Some(state))
}
fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(tmp, path)?;
    File::open(parent)?.sync_all()
}
#[derive(Default)]
struct Pending {
    bytes: Option<Vec<u8>>,
    closed: bool,
}
pub struct Writer {
    shared: Arc<(Mutex<Pending>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Writer {
    pub fn new(path: PathBuf) -> Self {
        let shared = Arc::new((Mutex::new(Pending::default()), Condvar::new()));
        let worker = shared.clone();
        let thread = std::thread::spawn(move || {
            let (lock, wake) = &*worker;
            let mut written = false;
            loop {
                let mut pending = lock.lock().unwrap();
                while pending.bytes.is_none() && !pending.closed {
                    pending = wake.wait(pending).unwrap();
                }
                if pending.bytes.is_none() && pending.closed {
                    break;
                }
                let start = Instant::now();
                if written {
                    while !pending.closed {
                        let remaining = SAVE_CEILING.saturating_sub(start.elapsed());
                        if remaining.is_zero() {
                            break;
                        }
                        let (next, timed) = wake
                            .wait_timeout(pending, SAVE_DEBOUNCE.min(remaining))
                            .unwrap();
                        pending = next;
                        if timed.timed_out() {
                            break;
                        }
                    }
                }
                let bytes = pending.bytes.take().unwrap();
                let closed = pending.closed;
                drop(pending);
                match atomic_write(&path, &bytes) {
                    Ok(()) => written = true,
                    Err(e) => eprintln!("state write failed: {e}"),
                }
                if closed {
                    break;
                }
            }
        });
        Self {
            shared,
            thread: Some(thread),
        }
    }
    pub fn submit(&self, bytes: Vec<u8>) {
        let (lock, wake) = &*self.shared;
        lock.lock().unwrap().bytes = Some(bytes);
        wake.notify_one();
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        let (lock, wake) = &*self.shared;
        lock.lock().unwrap().closed = true;
        wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
