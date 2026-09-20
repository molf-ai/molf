//! Running `git`: by argv, without a shell, with both pipes drained.

use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, channel},
    },
    time::Duration,
};

use molf_proto::{CallError, ErrorCode};

/// Variables that aim git at a repository other than the one in its working
/// directory. A daemon started from inside a hook or a `git` alias inherits
/// them, and every command below would then silently act on that other
/// repository. Nothing else of the environment is touched: hooks and signing
/// depend on it being the person's own.
const RETARGETING_ENV: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
];

/// How much of a failed command's output goes into `CallError::message`. It is
/// a diagnostic for a "details" view, and a hook is free to print megabytes;
/// the end of the output is where the reason is. Reaching the limit cuts the
/// text from the front and changes nothing about the outcome.
const DIAGNOSTIC_BYTES: usize = 16 * 1024;

/// How long the output pipes are waited on *after git has exited* while
/// nothing more arrives through them. Git's own output is complete by then
/// (what is left is at most a pipe buffer, read in microseconds); a pipe that
/// stays open belongs to something a hook left running in the background with
/// our stdout still in its hands. Waiting for that would keep the worktree
/// "busy" for as long as somebody's dev server lives. Progress resets the
/// clock, so a slow reader is never cut short — only silence is.
const ORPHANED_PIPE_GRACE: Duration = Duration::from_secs(2);

/// One pipe, read to its end on a thread of its own.
struct Drain {
    bytes: Arc<Mutex<Vec<u8>>>,
    done: Receiver<()>,
}

impl Drain {
    fn start(mut pipe: impl Read + Send + 'static) -> Self {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let (finished, done) = channel();
        let sink = bytes.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 16 * 1024];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => sink.lock().unwrap_or_else(PoisonError::into_inner).extend_from_slice(&chunk[..read]),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = finished.send(());
        });
        Self { bytes, done }
    }

    /// Called once the child has exited.
    fn finish(self) -> Vec<u8> {
        let step = Duration::from_millis(50);
        let (mut seen, mut silent) = (0, Duration::ZERO);
        while silent < ORPHANED_PIPE_GRACE {
            match self.done.recv_timeout(step) {
                Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    let now = self.bytes.lock().unwrap_or_else(PoisonError::into_inner).len();
                    silent = if now == seen { silent + step } else { Duration::ZERO };
                    seen = now;
                }
            }
        }
        std::mem::take(&mut *self.bytes.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

pub(crate) struct Finished {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// What writing to the child's stdin ended with. A broken pipe is not
    /// reported here: a child that exits early says why through its status.
    pub fed: io::Result<()>,
}

impl Finished {
    pub fn ok(&self) -> bool {
        self.status.success()
    }

    /// stderr, then stdout: hooks print to either.
    pub fn diagnostics(&self) -> String {
        let mut text = String::from_utf8_lossy(&self.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&self.stdout);
        if !stdout.trim().is_empty() {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&stdout);
        }
        let text = text.trim_end();
        match text.len().checked_sub(DIAGNOSTIC_BYTES) {
            Some(mut cut) if cut > 0 => {
                while !text.is_char_boundary(cut) {
                    cut += 1;
                }
                text[cut..].to_string()
            }
            _ => text.to_string(),
        }
    }

    pub fn failure(&self, what: &str) -> CallError {
        let detail = self.diagnostics();
        let ending = match self.status.code() {
            Some(code) => format!("exit {code}"),
            None => "terminated by a signal".to_string(),
        };
        CallError::failed(if detail.is_empty() {
            format!("{what}: {ending}")
        } else {
            format!("{what}: {ending}\n{detail}")
        })
    }
}

pub(crate) type Feed<'a> = &'a mut dyn FnMut(&mut dyn Write) -> io::Result<()>;

#[derive(Clone)]
pub(crate) struct Git {
    root: PathBuf,
    index: Option<PathBuf>,
    /// Every process started, for the tests that prove an idle panel starts
    /// none and for TS7.
    processes: Arc<AtomicU64>,
}

impl Git {
    pub fn new(root: &Path, processes: Arc<AtomicU64>) -> Self {
        Self { root: root.to_path_buf(), index: None, processes }
    }

    pub fn with_index(&self, index: PathBuf) -> Self {
        Self { index: Some(index), ..self.clone() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A command that only reads. `--no-optional-locks` keeps `status` from
    /// refreshing the index on disk, which would be a write caused by our own
    /// read — and the first half of a status → index → status loop (G3).
    pub fn read(&self, args: &[&OsStr]) -> Result<Finished, CallError> {
        self.run(false, args, None)
    }

    pub fn write(&self, args: &[&OsStr], feed: Option<Feed<'_>>) -> Result<Finished, CallError> {
        self.run(true, args, feed)
    }

    fn run(&self, locks: bool, args: &[&OsStr], feed: Option<Feed<'_>>) -> Result<Finished, CallError> {
        let mut command = Command::new("git");
        if !locks {
            command.arg("--no-optional-locks");
        }
        // A path is a path. Without this `:(glob)*.txt` is a pattern and a
        // Stage of one oddly named file becomes a Stage of every text file;
        // `--` alone does not change that (G4).
        command.arg("--literal-pathspecs");
        command
            .args(args)
            .current_dir(&self.root)
            // No terminal is attached and nobody would see the question. With
            // this git fails at once and says so, instead of waiting on a
            // prompt forever (G4).
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(if feed.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in RETARGETING_ENV {
            command.env_remove(name);
        }
        if let Some(index) = &self.index {
            command.env("GIT_INDEX_FILE", index);
        }
        self.processes.fetch_add(1, Ordering::Relaxed);
        let mut child = command.spawn().map_err(|error| {
            let code = if error.kind() == io::ErrorKind::NotFound { ErrorCode::Unsupported } else { ErrorCode::Failed };
            CallError::new(code).with_message(format!("cannot start git: {error}"))
        })?;

        let stdin = child.stdin.take();
        // Both pipes are read to the end while stdin is being written. Reading
        // them one after another deadlocks as soon as the child fills the one
        // nobody is reading (a chatty hook does).
        let out = Drain::start(child.stdout.take().expect("piped"));
        let err = Drain::start(child.stderr.take().expect("piped"));
        let fed = match (feed, stdin) {
            // `stdin` is dropped at the end of this arm, which is the EOF git
            // is waiting for.
            (Some(feed), Some(mut stdin)) => match feed(&mut stdin) {
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
                other => other,
            },
            _ => Ok(()),
        };
        let status = child
            .wait()
            // The one place where what git did cannot be known.
            .map_err(|error| CallError::new(ErrorCode::Unknown).with_message(format!("lost track of git: {error}")))?;
        let (out, err) = (out.finish(), err.finish());
        Ok(Finished { status, stdout: out, stderr: err, fed })
    }
}

/// `prefix` and `path` joined into one argument, byte for byte.
pub(crate) fn joined(prefix: &str, path: &OsStr) -> OsString {
    let mut argument = OsString::from(prefix);
    argument.push(path);
    argument
}

pub(crate) fn args<'a>(fixed: &'a [&'a str]) -> Vec<&'a OsStr> {
    fixed.iter().map(OsStr::new).collect()
}

pub(crate) fn trimmed(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_string()
}
