//! The local recogniser (D385): faster-whisper in a Python process of its
//! own, which the daemon starts, keeps with its model loaded between
//! recordings, starts again when it dies and ends when it has had nothing
//! to do for a while.
//!
//! Python rather than a binding in this process: faster-whisper is where
//! whisper is fast on a GPU and good at Russian with English words in it,
//! it is what the person may already have installed, and a crash in CUDA
//! or a model too big for memory ends that process and not the daemon with
//! every terminal in it. One process for many recordings rather than one
//! per recording: loading large-v3-turbo is two seconds on a GPU, and a
//! voice note is a fifth of that once it is loaded.
//!
//! The helper is `whisper/transcribe.py`, built into this crate and
//! written next to the daemon's state by [`install`]; its docstring is the
//! protocol. A recording goes to it as bytes after a line of JSON, never
//! through a file: it is never on disk.

use std::{
    collections::VecDeque,
    io::{BufRead as _, BufReader, Read, Write as _},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use molf_platform::process::Group;
use serde_json::{Value, json};

use crate::Error;

/// The helper as this build has it.
pub const HELPER: &str = include_str!("../whisper/transcribe.py");

/// The Python run when `voice.whisper.command` names none.
#[cfg(not(windows))]
pub const DEFAULT_PYTHON: &str = "python3";
#[cfg(windows)]
pub const DEFAULT_PYTHON: &str = "python";

/// How long a worker may take to say it is ready. The first use of a model
/// downloads it — 1.6 GB for large-v3-turbo, 3 GB for large-v3 — and the
/// person waits for that once.
const LOAD: Duration = Duration::from_secs(15 * 60);

/// What a recording may take beyond its own length times [`pace`]: reading
/// the file, the VAD and finding the language, before the helper says how
/// long the recording is. Short, so that a worker that hangs costs the
/// recordings waiting behind it seconds and not a minute.
const SLACK: Duration = Duration::from_secs(20);

/// How many times its own length a recording may take where the model
/// runs: a large model on a GPU is twenty times faster than speech, on a
/// processor about as fast — and a slow one is not killed for being slow.
fn pace(device: &str) -> f64 {
    if device == "cuda" { 2.0 } else { 6.0 }
}

/// How long a worker asked to get ready waits for its recording, whatever
/// `unload_after_minutes` says: the longest recording the window makes, and
/// a minute. The person is talking meanwhile.
const HOLD: Duration = Duration::from_secs((crate::MAX_AUDIO_BYTES / 32_000) as u64 + 60);

/// How often a load under way looks whether it is still wanted.
const POLL: Duration = Duration::from_millis(200);

/// How often an idle worker is looked at when nothing sooner is due.
const LOOK: Duration = Duration::from_secs(60);

/// The lines of the helper's standard error kept for a message: the end of
/// a Python traceback is the exception.
const TAIL: usize = 12;

/// Writes the helper into `dir` unless this build's is there already, and
/// says where it is.
pub fn install(dir: &Path) -> std::io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = dir.join("transcribe.py");
    if std::fs::read_to_string(&path).is_ok_and(|there| there == HELPER) {
        return Ok(path);
    }
    std::fs::create_dir_all(dir)?;
    // Through another name: a worker starting meanwhile reads the old file
    // or this one, never half of it. A name of each call's own: two first
    // uses after an upgrade — a `PrepareTranscribe` and a `Transcribe`, two
    // clients — write at once, and a shared name would be renamed away
    // under one of them.
    let next = dir.join(format!(".transcribe.py.{}.{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&next, HELPER)?;
    std::fs::rename(&next, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&next);
    })?;
    Ok(path)
}

/// What a worker is started with. A change of any of it is a new worker:
/// the model is loaded once, for one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    /// The Python and its arguments; empty is [`DEFAULT_PYTHON`].
    pub python: Vec<String>,
    pub helper: PathBuf,
    pub model: String,
    pub device: String,
    pub compute_type: String,
}

impl Setup {
    fn command(&self) -> Vec<String> {
        if self.python.is_empty() { vec![DEFAULT_PYTHON.to_string()] } else { self.python.clone() }
    }

    /// The command as a person would type it, for a message.
    pub fn shown(&self) -> String {
        self.command().join(" ")
    }
}

/// What one recording is heard with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hints {
    /// As whisper names languages (`"ru"`); `None` detects.
    pub language: Option<String>,
    pub prompt: Option<String>,
    /// The person's vocabulary, as faster-whisper's hotwords.
    pub hotwords: Vec<String>,
}

/// A worker with its model loaded, as it said.
#[derive(Debug, Clone, PartialEq)]
pub struct Ready {
    pub model: String,
    /// Where it runs: `cuda` or `cpu`, never `auto`.
    pub device: String,
    pub compute_type: String,
    /// How long the load and one run of a second of silence took.
    pub load: Duration,
    /// What failed before it, when `auto` fell back from the GPU.
    pub fallback: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub text: String,
    /// What was heard, or what it was told.
    pub language: Option<String>,
    pub audio_seconds: f64,
    /// From the request written to the answer read.
    pub took: Duration,
}

/// The one worker of a daemon, and what keeps it. Recordings take turns:
/// a GPU runs one model at a time anyway.
pub struct Warm {
    slot: Mutex<Slot>,
    /// The worker being started, while its model loads under the slot's
    /// lock: what a change of settings can stop without that lock. A
    /// download that stalls would otherwise hold every recording, and the
    /// change meant to fix it, for the whole of [`LOAD`].
    loading: Mutex<Option<Loading>>,
    /// Wakes the thread that ends an idle worker: it was used, replaced,
    /// or given another time to wait.
    changed: Condvar,
    load: Duration,
    slack: Duration,
    me: Weak<Warm>,
}

#[derive(Default)]
struct Slot {
    worker: Option<Worker>,
    /// `voice.whisper.unload_after_minutes` as of the last use.
    idle: Option<Duration>,
    /// Whether the thread that ends an idle worker runs.
    watched: bool,
}

struct Loading {
    setup: Setup,
    stop: Arc<AtomicBool>,
}

/// The load of `setup` is under way until this is dropped.
struct Registered<'a> {
    loading: &'a Mutex<Option<Loading>>,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        *self.loading.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

impl Warm {
    pub fn new() -> Arc<Warm> {
        Self::with_limits(LOAD, SLACK)
    }

    /// With other waits than a person's: for tests that cannot wait minutes.
    pub fn with_limits(load: Duration, slack: Duration) -> Arc<Warm> {
        Arc::new_cyclic(|me| Warm {
            slot: Mutex::default(),
            loading: Mutex::default(),
            changed: Condvar::new(),
            load,
            slack,
            me: me.clone(),
        })
    }

    /// The worker for `setup` — started unless it runs — once its model is
    /// loaded. `idle` is how long it may then do nothing before it is ended;
    /// the recording this prepares for is waited for longer ([`HOLD`]), so
    /// that `0` — gone after each recording — does not end it before it.
    pub fn prepare(&self, setup: &Setup, idle: Option<Duration>) -> Result<Ready, Error> {
        let mut slot = self.lock();
        slot.idle = idle;
        let worker = self.ensure(&mut slot, setup)?;
        worker.used = Instant::now();
        worker.awaited = true;
        let ready = worker.ready.clone();
        self.changed.notify_all();
        Ok(ready)
    }

    /// `audio` heard by the worker for `setup`: any container PyAV reads,
    /// the window's WAV among them.
    pub fn transcribe(
        &self,
        setup: &Setup,
        idle: Option<Duration>,
        hints: &Hints,
        audio: &[u8],
    ) -> Result<Transcript, Error> {
        let mut slot = self.lock();
        slot.idle = idle;
        let heard = self.hear(&mut slot, setup, hints, audio);
        self.changed.notify_all();
        heard
    }

    fn hear(&self, slot: &mut Slot, setup: &Setup, hints: &Hints, audio: &[u8]) -> Result<Transcript, Error> {
        let mut again = false;
        loop {
            let worker = self.ensure(slot, setup)?;
            match worker.run(hints, audio, self.slack) {
                Ok(transcript) => {
                    worker.used = Instant::now();
                    worker.awaited = false;
                    return Ok(transcript);
                }
                Err(Run::Refused(said)) => {
                    worker.used = Instant::now();
                    worker.awaited = false;
                    return Err(Error::Recogniser(said));
                }
                // It went before it heard anything — killed, or out of
                // memory while idle: once more, with a new one.
                Err(Run::Deaf) if !again => {
                    tracing::info!("the recogniser had ended; starting it again");
                    slot.worker = None;
                    again = true;
                }
                Err(Run::Deaf) => {
                    let said = slot.worker.take().map(Worker::ended).unwrap_or_default();
                    return Err(Error::Recogniser(said));
                }
                Err(Run::Gone(said)) => {
                    // Ended now rather than kept: what it does next is
                    // unknown, and the next recording starts a fresh one.
                    let ended = slot.worker.take().map(Worker::ended).unwrap_or_default();
                    return Err(Error::Recogniser(if ended.is_empty() { said } else { format!("{said}: {ended}") }));
                }
            }
        }
    }

    /// Ends the worker now: another provider was chosen, or voice was
    /// turned off, and its memory is somebody else's.
    pub fn unload(&self) {
        self.keep_only(None);
    }

    /// Ends the worker unless it is the one for `wanted` — the settings
    /// changed, and a model nobody will use is memory freed now. Decided
    /// under the lock, against the worker there is then: a recording with
    /// the new settings may have started one already, and it stays. A load
    /// of another setup still under way is stopped first, so that the lock
    /// it holds comes free.
    pub fn keep_only(&self, wanted: Option<&Setup>) {
        if let Some(loading) = &*self.loading.lock().unwrap_or_else(PoisonError::into_inner)
            && wanted != Some(&loading.setup)
        {
            loading.stop.store(true, Ordering::Release);
        }
        let mut slot = self.lock();
        if slot.worker.as_ref().is_some_and(|worker| wanted != Some(&worker.setup)) {
            slot.worker = None;
            tracing::info!("the recogniser was ended");
            self.changed.notify_all();
        }
    }

    /// The worker's process, while there is one.
    pub fn pid(&self) -> Option<u32> {
        self.lock().worker.as_ref().map(|worker| worker.process.child.id())
    }

    fn lock(&self) -> MutexGuard<'_, Slot> {
        // Only this type takes it, and a panic under it leaves at worst a
        // worker that the next use replaces.
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ensure<'a>(&self, slot: &'a mut Slot, setup: &Setup) -> Result<&'a mut Worker, Error> {
        let fit = slot.worker.as_mut().is_some_and(|worker| worker.setup == *setup && worker.alive());
        if !fit {
            if slot.worker.take().is_some() {
                tracing::info!("the recogniser's setup changed, or it ended: starting another");
            }
            let stop = Arc::new(AtomicBool::new(false));
            *self.loading.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(Loading { setup: setup.clone(), stop: stop.clone() });
            let registered = Registered { loading: &self.loading };
            let started = Worker::start(setup, self.load, &stop);
            drop(registered);
            slot.worker = Some(started?);
            self.watch(slot);
        }
        Ok(slot.worker.as_mut().expect("started above"))
    }

    /// A thread that ends the worker once it has been idle long enough, or
    /// reaps it once it has died, and ends itself with the worker. It holds
    /// the `Warm` while a worker lives, and lets it go with the worker.
    ///
    /// Outside `contain` in the daemon, where a panic is an abort of every
    /// terminal (D343): nothing here may panic, and the arithmetic on a
    /// time from daemon.json is checked — a time too far to reach is never.
    fn watch(&self, slot: &mut Slot) {
        if slot.watched {
            return;
        }
        let me = self.me.clone();
        let spawned = std::thread::Builder::new().name("whisper-idle".into()).spawn(move || {
            let Some(warm) = me.upgrade() else { return };
            let mut slot = warm.lock();
            loop {
                let idle = slot.idle;
                let Some(worker) = slot.worker.as_mut() else {
                    slot.watched = false;
                    return;
                };
                if !worker.alive() {
                    // It died between recordings: reaped now rather than
                    // kept as a zombie until the next one.
                    tracing::info!("the recogniser had ended");
                    slot.worker = None;
                    slot.watched = false;
                    return;
                }
                let wait = match idle.map(|idle| if worker.awaited { idle.max(HOLD) } else { idle }) {
                    None => LOOK,
                    Some(keep) => match worker.used.checked_add(keep) {
                        None => LOOK,
                        Some(until) => match until.checked_duration_since(Instant::now()) {
                            Some(left) if !left.is_zero() => left.min(LOOK),
                            _ => {
                                tracing::info!(idle = ?keep, "the recogniser was idle; its model leaves memory");
                                slot.worker = None;
                                slot.watched = false;
                                return;
                            }
                        },
                    },
                };
                slot = warm.changed.wait_timeout(slot, wait).unwrap_or_else(PoisonError::into_inner).0;
            }
        });
        match spawned {
            Ok(_) => slot.watched = true,
            Err(error) => tracing::warn!("no thread to end an idle recogniser: {error}"),
        }
    }
}

/// A child that ends with what holds it, so that no path leaves a model in
/// memory. With its group: a command such as `uv run … python` makes the
/// Python a grandchild, which a kill of the child alone would leave with
/// its model in the GPU.
struct Process {
    child: Child,
    group: Group,
}

/// How long a worker whose input was closed is given to leave on its own.
/// Python then shuts down as it should — CUDA's context, the children of
/// its libraries — where a kill leaves those to complain in the log.
const GRACE: Duration = Duration::from_secs(2);

impl Process {
    /// Ends the group, then the child: the group while its leader is
    /// unreaped, so that its number is still the group's.
    fn kill(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.group.kill();
        }
        let _ = self.child.kill();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Its input is closed by now (`Worker` drops the pipe first): an
        // idle helper reads the end and leaves, and a wrapper with it.
        let until = Instant::now() + GRACE;
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.kill();
        let _ = self.child.wait();
    }
}

struct Worker {
    setup: Setup,
    stdin: ChildStdin,
    lines: Receiver<Value>,
    /// The last lines of its standard error, and whether it was closed.
    said: Arc<Mutex<VecDeque<String>>>,
    closed: Arc<AtomicBool>,
    ready: Ready,
    next: u64,
    used: Instant,
    /// Got ready for a recording that has not come yet.
    awaited: bool,
    // Last: dropped after the pipes, so the kill comes to a process whose
    // input is already closed.
    process: Process,
}

/// Why a recording got no text.
enum Run {
    /// The helper could not hear this recording, and said why.
    Refused(String),
    /// It could not be written to: it had ended before.
    Deaf,
    /// It ended or stopped answering while it had the recording.
    Gone(String),
}

impl Worker {
    /// `stop` set while it loads ends it: the settings it was started
    /// with are no longer the daemon's.
    fn start(setup: &Setup, load: Duration, stop: &AtomicBool) -> Result<Worker, Error> {
        let command = setup.command();
        let shown = setup.shown();
        let started = Instant::now();
        let mut spawn = Command::new(&command[0]);
        spawn
            .args(&command[1..])
            .arg(&setup.helper)
            .args(["--model", &setup.model, "--device", &setup.device, "--compute-type", &setup.compute_type])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Group::prepare(&mut spawn);
        // A process that lives as long as the daemon holds none of its
        // descriptors — a PTY's master opened a moment before (D153).
        #[cfg(unix)]
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            use std::os::unix::process::CommandExt as _;
            spawn.pre_exec(|| {
                molf_platform::fds::cloexec_above_stderr();
                Ok(())
            });
        }
        let mut child =
            spawn.spawn().map_err(|error| Error::NoPython { command: shown.clone(), message: error.to_string() })?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let group = Group::of(&child);
        let process = Process { child, group };
        let (Some(stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
            return Err(Error::Recogniser("no pipes to the recogniser".into()));
        };

        let (sender, lines) = mpsc::channel();
        let reader = std::thread::Builder::new().name("whisper-out".into()).spawn(move || {
            for line in lossy_lines(stdout) {
                match serde_json::from_str::<Value>(&line) {
                    Ok(value) if value.is_object() => {
                        if sender.send(value).is_err() {
                            return;
                        }
                    }
                    // The helper keeps everybody else off this pipe; a
                    // line that is not ours is said and passed over.
                    _ => tracing::debug!(line, "not the recogniser's protocol"),
                }
            }
        });
        let said = Arc::new(Mutex::new(VecDeque::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let (tail, done) = (said.clone(), closed.clone());
        let errors = std::thread::Builder::new().name("whisper-err".into()).spawn(move || {
            for line in lossy_lines(stderr) {
                tracing::debug!(target: "molf_voice::whisper", "{line}");
                let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
                if tail.len() == TAIL {
                    tail.pop_front();
                }
                tail.push_back(line);
            }
            done.store(true, Ordering::Release);
        });
        if let Err(error) = reader.and(errors) {
            return Err(Error::Recogniser(format!("no thread to read the recogniser: {error}")));
        }

        let mut worker = Worker {
            setup: setup.clone(),
            stdin,
            lines,
            said,
            closed,
            ready: Ready {
                model: setup.model.clone(),
                device: setup.device.clone(),
                compute_type: setup.compute_type.clone(),
                load: Duration::ZERO,
                fallback: None,
            },
            next: 0,
            used: Instant::now(),
            awaited: false,
            process,
        };
        let deadline = started.checked_add(load);
        let first = loop {
            if stop.load(Ordering::Acquire) {
                return Err(Error::Recogniser(format!(
                    "the load of {} was stopped: the settings changed",
                    setup.model
                )));
            }
            let left = deadline.map_or(POLL, |deadline| deadline.saturating_duration_since(Instant::now()));
            if left.is_zero() {
                return Err(Error::Recogniser(format!(
                    "{} was not loaded after {} minutes",
                    setup.model,
                    load.as_secs() / 60
                )));
            }
            match worker.lines.recv_timeout(left.min(POLL)) {
                Ok(first) => break first,
                Err(RecvTimeoutError::Timeout) => {}
                // It ended before it said a word: not a Python, a Python
                // too old for the helper, a command that is not one.
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Error::Recogniser(format!("{shown} ended before loading: {}", worker.ended())));
                }
            }
        };
        if let Some(fatal) = first.get("fatal") {
            let message = text(fatal, "message");
            return Err(match fatal.get("kind").and_then(Value::as_str) {
                Some("no_faster_whisper") => Error::NoWhisper { command: shown, message },
                Some("no_model") => Error::NoModel { model: setup.model.clone(), message },
                _ => Error::Recogniser(message),
            });
        }
        let Some(ready) = first.get("ready") else {
            return Err(Error::Recogniser(format!("an unexpected first word: {first}")));
        };
        worker.ready = Ready {
            model: setup.model.clone(),
            device: text(ready, "device"),
            compute_type: text(ready, "compute_type"),
            load: started.elapsed(),
            fallback: ready.get("fallback").and_then(Value::as_str).map(str::to_string),
        };
        tracing::info!(
            model = %setup.model,
            device = %worker.ready.device,
            compute_type = %worker.ready.compute_type,
            elapsed = ?worker.ready.load,
            fallback = ?worker.ready.fallback,
            "the recogniser is ready"
        );
        Ok(worker)
    }

    fn alive(&mut self) -> bool {
        matches!(self.process.child.try_wait(), Ok(None))
    }

    fn run(&mut self, hints: &Hints, audio: &[u8], slack: Duration) -> Result<Transcript, Run> {
        self.next += 1;
        let id = self.next;
        let header = json!({
            "id": id,
            "bytes": audio.len(),
            "language": hints.language,
            "prompt": hints.prompt,
            "hotwords": hotwords(&hints.hotwords),
        });
        let started = Instant::now();
        let written = self
            .stdin
            .write_all(format!("{header}\n").as_bytes())
            .and_then(|()| self.stdin.write_all(audio))
            .and_then(|()| self.stdin.flush());
        if let Err(error) = written {
            tracing::debug!("the recogniser does not listen: {error}");
            return Err(Run::Deaf);
        }
        // Until the helper says how long the recording is: its length as
        // the window's WAV, 32 KB a second. A compressed file is longer
        // than its bytes say — a voice note in Opus ten times — and is
        // given its due once its length is known.
        let pace = pace(&self.ready.device);
        let mut deadline = within(started, slack, pace, audio.len() as f64 / 32_000.0);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = match self.lines.recv_timeout(left) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => {
                    return Err(Run::Gone(format!(
                        "no answer after {} seconds",
                        deadline.saturating_duration_since(started).as_secs()
                    )));
                }
                Err(RecvTimeoutError::Disconnected) => return Err(Run::Gone("it stopped".into())),
            };
            if let Some(fatal) = line.get("fatal") {
                return Err(Run::Gone(text(fatal, "message")));
            }
            if line.get("id").and_then(Value::as_u64) != Some(id) {
                tracing::debug!(%line, "an answer to another recording");
                continue;
            }
            // How long the recording is, before its decoding: the time it
            // may take from now on.
            if line.get("text").is_none()
                && line.get("error").is_none()
                && let Some(seconds) = line.get("audio_seconds").and_then(Value::as_f64)
            {
                deadline = deadline.max(within(Instant::now(), slack, pace, seconds));
                continue;
            }
            if let Some(error) = line.get("error") {
                return Err(Run::Refused(error.as_str().map_or_else(|| error.to_string(), str::to_string)));
            }
            let Some(text) = line.get("text").and_then(Value::as_str) else {
                return Err(Run::Refused(format!("an answer without text: {line}")));
            };
            return Ok(Transcript {
                text: text.trim().to_string(),
                language: line.get("language").and_then(Value::as_str).map(str::to_string).or(hints.language.clone()),
                audio_seconds: line.get("audio_seconds").and_then(Value::as_f64).unwrap_or_default(),
                took: started.elapsed(),
            });
        }
    }

    /// How it ended, for a message: the exit and the last of what it said.
    fn ended(mut self) -> String {
        self.process.kill();
        let status = self.process.child.wait().map(|status| status.to_string()).ok();
        // Its standard error is read on a thread: give it a moment to
        // reach the end.
        let until = Instant::now() + Duration::from_secs(1);
        while !self.closed.load(Ordering::Acquire) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let tail = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        let last: Vec<&str> =
            tail.iter().map(|line| line.trim()).filter(|line| said_by_it(line)).rev().take(2).collect();
        let last: Vec<&str> = last.into_iter().rev().collect();
        match (status, last.is_empty()) {
            (Some(status), false) => format!("{status}; {}", last.join(" / ")),
            (Some(status), true) => status,
            (None, _) => last.join(" / "),
        }
    }
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// The words as one line for faster-whisper, which puts it before every
/// window as if it were the text before. Ended with a full stop: after a
/// list without one, large-v3-turbo wrote the windows after the first
/// without their full stops as well (opolelink, 2026-10-19).
fn hotwords(words: &[String]) -> Option<String> {
    let line = words.join(", ");
    match line.chars().last() {
        None => None,
        Some('.' | '!' | '?' | '…') => Some(line),
        Some(_) => Some(line + "."),
    }
}

/// `seconds` of audio, at `pace`, after `slack`, from `from`. The seconds
/// are the helper's word: a value that is not a time adds nothing, and a
/// time too far to reach is a day.
fn within(from: Instant, slack: Duration, pace: f64, seconds: f64) -> Instant {
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    let audio = Duration::try_from_secs_f64(seconds * pace).unwrap_or_default().min(DAY);
    from.checked_add(slack.saturating_add(audio)).or_else(|| from.checked_add(DAY)).unwrap_or(from)
}

/// A pipe's lines, whatever their bytes: a library that prints a line that
/// is not UTF-8 must not end the reading, or the helper blocks once the
/// pipe is full and every recording after that waits for nothing.
fn lossy_lines(pipe: impl Read) -> impl Iterator<Item = String> {
    let mut pipe = BufReader::new(pipe);
    std::iter::from_fn(move || {
        let mut line = Vec::new();
        match pipe.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                while line.last().is_some_and(|byte| matches!(byte, b'\n' | b'\r')) {
                    line.pop();
                }
                Some(String::from_utf8_lossy(&line).into_owned())
            }
        }
    })
}

/// Whether a line of the helper's standard error is worth a person's
/// reading in a message: a Python warning — a leaked semaphore at
/// shutdown, a deprecation — and the source line under it are not why it
/// failed.
fn said_by_it(line: &str) -> bool {
    !line.is_empty() && !line.contains("Warning: ") && !line.starts_with("warnings.warn(")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The stub of faster-whisper and CTranslate2 the real helper runs
    /// against: answers made from the recording's bytes, no model.
    const STUB: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/whisper/stub");

    /// Whether there is a Python to run the helper with. Without one these
    /// tests say so and pass: the helper is Python, and what is tested is
    /// the conversation with it.
    fn python() -> bool {
        let there = Command::new("python3").arg("--version").output().is_ok_and(|out| out.status.success());
        if !there {
            eprintln!("no python3: the recogniser's tests are skipped");
        }
        there
    }

    fn setup(dir: &Path, model: &str) -> Setup {
        Setup {
            // `-S`: no site-packages, so a faster-whisper installed on this
            // machine is never the one under test.
            // `-B`: no bytecode written into the source tree.
            python: vec!["env".into(), format!("PYTHONPATH={STUB}"), "python3".into(), "-S".into(), "-B".into()],
            helper: install(dir).unwrap(),
            model: model.into(),
            device: "auto".into(),
            compute_type: "auto".into(),
        }
    }

    fn hints() -> Hints {
        Hints { language: Some("ru".into()), prompt: Some("Claude, worktree.".into()), hotwords: vec![] }
    }

    #[test]
    fn the_helper_is_written_once_and_again_when_it_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = install(dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), HELPER);
        std::fs::write(&path, "old").unwrap();
        install(dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), HELPER, "an older build's is replaced");
    }

    #[test]
    fn first_uses_at_once_both_get_the_helper() {
        for _ in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("transcribe.py"), "an older build's").unwrap();
            let both: Vec<_> = (0..4)
                .map(|_| {
                    let dir = dir.path().to_path_buf();
                    std::thread::spawn(move || install(&dir))
                })
                .collect();
            for one in both {
                assert!(one.join().unwrap().is_ok());
            }
            assert_eq!(std::fs::read_to_string(dir.path().join("transcribe.py")).unwrap(), HELPER);
            let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
            assert_eq!(left, ["transcribe.py"], "no temporary file left");
        }
    }

    #[test]
    fn recordings_are_heard_by_one_warm_worker_with_their_hints() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let warm = Warm::new();
        let setup = setup(dir.path(), "large-v3-turbo");
        let ready = warm.prepare(&setup, None).unwrap();
        // The stub's CUDA sees a GPU and fails on it, as a machine with
        // the libraries missing does: `auto` goes on to the processor.
        assert_eq!((ready.device.as_str(), ready.compute_type.as_str()), ("cpu", "int8"));
        assert!(ready.fallback.as_deref().unwrap_or_default().contains("CUDA"), "{ready:?}");
        let pid = warm.pid().unwrap();

        let mut hints = hints();
        hints.hotwords = vec!["flof".into(), "opolelink".into()];
        let heard = warm.transcribe(&setup, None, &hints, b"ECHO:Hello").unwrap();
        assert_eq!(heard.text, "Hello | ru | Claude, worktree. | flof, opolelink.");
        assert_eq!(heard.language.as_deref(), Some("ru"));
        let detected = warm.transcribe(&setup, None, &Hints::default(), b"ECHO:Hi").unwrap();
        assert_eq!(detected.text, "Hi | auto | - | -", "nothing said is nothing sent");
        assert_eq!(detected.language.as_deref(), Some("en"), "what it detected");
        assert_eq!(warm.pid(), Some(pid), "one process, one load");
    }

    #[test]
    fn repetition_and_captions_of_silence_are_not_text() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (warm, setup) = (Warm::new(), setup(dir.path(), "small"));
        let looped = "SAY:сделай коммит и запушь, сделай коммит и запушь, сделай коммит и запушь в main";
        let heard = warm.transcribe(&setup, None, &Hints::default(), looped.as_bytes()).unwrap();
        assert_eq!(heard.text, "сделай коммит и запушь в main");
        let ghost = warm.transcribe(&setup, None, &Hints::default(), "SAY:Продолжение следует...".as_bytes());
        assert_eq!(ghost.unwrap().text, "", "said over silence, not by the person");
    }

    #[test]
    fn a_caption_of_silence_is_left_out_where_it_comes() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (warm, setup) = (Warm::new(), setup(dir.path(), "small"));
        let ru = hints();
        let heard = |hints: &Hints, said: &str| warm.transcribe(&setup, None, hints, said.as_bytes()).unwrap().text;
        assert_eq!(heard(&ru, "SEGS:Сделай коммит.|Продолжение следует..."), "Сделай коммит.");
        assert_eq!(heard(&ru, "SEGS:Сделай коммит.| Thank you."), "Сделай коммит.", "English after Russian");
        let en = Hints { language: Some("en".into()), ..Hints::default() };
        assert_eq!(heard(&en, "SEGS:Merge it.|Thank you."), "Merge it. Thank you.", "said, in English");
        assert_eq!(heard(&ru, "SEGS:Thank you for the review, merge it."), "Thank you for the review, merge it.");
    }

    #[test]
    fn hotwords_are_one_sentence() {
        assert_eq!(hotwords(&[]), None);
        assert_eq!(hotwords(&["flof".into(), "Claude Code".into()]).as_deref(), Some("flof, Claude Code."));
        assert_eq!(hotwords(&["ready?".into()]).as_deref(), Some("ready?"));
    }

    #[test]
    fn a_recording_it_cannot_hear_leaves_the_worker_as_it_was() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (warm, setup) = (Warm::new(), setup(dir.path(), "small"));
        let refused = warm.transcribe(&setup, None, &hints(), b"FAIL").unwrap_err();
        assert_eq!(refused, Error::Recogniser("ValueError: Invalid data found when processing input".into()));
        let pid = warm.pid();
        assert!(warm.transcribe(&setup, None, &hints(), b"SAY:ok").is_ok());
        assert_eq!(warm.pid(), pid);
    }

    #[test]
    fn the_options_an_older_faster_whisper_lacks_are_all_it_goes_without() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let warm = Warm::new();
        let mut hints = hints();
        hints.hotwords = vec!["flof".into()];
        let now = warm.transcribe(&setup(dir.path(), "small"), None, &hints, b"OPTS").unwrap().text;
        assert_eq!(
            now,
            "beam_size condition_on_previous_text hallucination_silence_threshold hotwords initial_prompt language \
             vad_filter word_timestamps condition_on_previous_text=False"
        );
        let old = warm.transcribe(&setup(dir.path(), "old"), None, &hints, b"OPTS").unwrap().text;
        assert_eq!(
            old,
            "beam_size condition_on_previous_text initial_prompt language vad_filter condition_on_previous_text=False",
            "no conditioning on the previous window, whatever the version: it is what stops the repetition"
        );
    }

    #[test]
    fn a_compressed_recording_is_given_the_time_its_length_needs() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // Ten bytes are a third of a millisecond of the window's WAV; the
        // stub says they are a minute long and decodes them for a second,
        // as Opus is: by its bytes alone it would have timed out.
        let warm = Warm::with_limits(LOAD, Duration::from_millis(300));
        let setup = setup(dir.path(), "small");
        let heard = warm.transcribe(&setup, None, &hints(), b"SLOW:60:1").unwrap();
        assert_eq!(heard.text, "slow");
        let pid = warm.pid();
        // And told it is short, a hang is found out by the short time.
        let started = Instant::now();
        assert!(warm.transcribe(&setup, None, &hints(), b"SLOW:0.01:30").is_err());
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        assert_ne!(warm.pid(), pid);
    }

    #[test]
    fn standard_error_that_is_not_text_is_read_to_its_end() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let warm = Warm::with_limits(LOAD, Duration::from_secs(5));
        let setup = setup(dir.path(), "small");
        // Ten times what a pipe holds: a reader that stopped at the first
        // such line would leave the helper blocked on its next write.
        for _ in 0..2 {
            assert_eq!(warm.transcribe(&setup, None, &hints(), b"NOISE").unwrap().text, "noise");
        }
    }

    #[test]
    fn a_worker_that_died_is_started_again() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (warm, setup) = (Warm::new(), setup(dir.path(), "small"));
        // Mid-recording: that one fails, with how it ended.
        let crashed = warm.transcribe(&setup, None, &hints(), b"CRASH").unwrap_err();
        let Error::Recogniser(said) = crashed else { panic!("{crashed:?}") };
        assert!(said.contains("it stopped") && said.contains("exit status: 3"), "{said}");
        assert!(said.contains("out of memory"), "its last words: {said}");
        assert!(!said.contains("semaphore") && !said.contains("warnings.warn"), "not Python's warning: {said}");
        assert_eq!(warm.pid(), None);
        // Between recordings: the next one does not notice.
        assert!(warm.transcribe(&setup, None, &hints(), b"SAY:one").is_ok());
        let pid = warm.pid().unwrap();
        Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(warm.transcribe(&setup, None, &hints(), b"SAY:two").unwrap().text, "two");
        assert_ne!(warm.pid(), Some(pid));
    }

    #[test]
    fn a_python_behind_a_wrapper_is_ended_with_it() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let warm = Warm::with_limits(LOAD, Duration::from_millis(500));
        let mut wrapped = setup(dir.path(), "small");
        // As `uv run … python`: a shell that waits for the Python it starts
        // (`; :` keeps it from becoming that Python), which is a grandchild.
        let python = std::mem::take(&mut wrapped.python);
        wrapped.python = ["sh", "-c", "\"$@\"; :", "sh"].into_iter().map(String::from).chain(python).collect();
        let hung = warm.transcribe(&wrapped, None, &hints(), b"HANG").unwrap_err();
        let Error::Recogniser(said) = hung else { panic!("{hung:?}") };
        let pid = said.split("hanging as ").nth(1).and_then(|rest| rest.split_whitespace().next()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        let alive = || Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().unwrap().success();
        while alive() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!alive(), "the Python under the shell is gone too: {said}");
    }

    #[test]
    fn a_worker_that_stops_answering_is_ended() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let warm = Warm::with_limits(LOAD, Duration::from_millis(500));
        let setup = setup(dir.path(), "small");
        let started = Instant::now();
        let hung = warm.transcribe(&setup, None, &hints(), b"HANG").unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(matches!(&hung, Error::Recogniser(said) if said.starts_with("no answer")), "{hung:?}");
        assert_eq!(warm.pid(), None);
        assert!(warm.transcribe(&setup, None, &hints(), b"SAY:back").is_ok());
    }

    #[test]
    fn no_python_no_faster_whisper_and_no_model_are_told_apart() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let warm = Warm::new();
        let mut absent = setup(dir.path(), "small");
        absent.python = vec!["/nonexistent/python3".into()];
        let error = warm.prepare(&absent, None).unwrap_err();
        assert!(matches!(&error, Error::NoPython { command, .. } if command == "/nonexistent/python3"), "{error:?}");

        let mut bare = setup(dir.path(), "small");
        bare.python = vec!["python3".into(), "-S".into()];
        let error = warm.prepare(&bare, None).unwrap_err();
        assert!(
            matches!(&error, Error::NoWhisper { command, message } if command == "python3 -S" && message.contains("faster_whisper")),
            "{error:?}"
        );

        let error = warm.prepare(&setup(dir.path(), "missing"), None).unwrap_err();
        assert!(
            matches!(&error, Error::NoModel { model, message } if model == "missing" && message.contains("Repository Not Found")),
            "{error:?}"
        );

        let mut cuda = setup(dir.path(), "small");
        cuda.device = "cuda".into();
        let error = warm.prepare(&cuda, None).unwrap_err();
        assert!(
            matches!(&error, Error::NoModel { message, .. } if message.contains("CUDA")),
            "no fallback when asked for the GPU: {error:?}"
        );

        let mut shell = setup(dir.path(), "small");
        shell.python = vec!["sh".into(), "-c".into(), "echo not python >&2; exit 4".into()];
        let error = warm.prepare(&shell, None).unwrap_err();
        assert!(matches!(&error, Error::Recogniser(said) if said.contains("not python")), "{error:?}");
        assert_eq!(warm.pid(), None, "nothing half-started is kept");
    }

    /// Waits up to five seconds for the worker to be gone.
    fn gone(warm: &Warm) -> bool {
        let until = Instant::now() + Duration::from_secs(5);
        while warm.pid().is_some() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        warm.pid().is_none()
    }

    #[test]
    fn another_model_is_another_worker_and_an_idle_one_leaves() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let warm = Warm::new();
        warm.prepare(&setup(dir.path(), "small"), None).unwrap();
        let first = warm.pid().unwrap();
        let ready = warm.prepare(&setup(dir.path(), "medium"), None).unwrap();
        assert_eq!(ready.model, "medium");
        let second = warm.pid().unwrap();
        assert_ne!(first, second);
        let idle = Some(Duration::from_millis(300));
        assert!(warm.transcribe(&setup(dir.path(), "medium"), idle, &hints(), b"SAY:x").is_ok());
        assert!(gone(&warm), "idle past its time: ended");
        // And back on the next use.
        assert!(warm.transcribe(&setup(dir.path(), "medium"), None, &hints(), b"SAY:x").is_ok());
        warm.unload();
        assert_eq!(warm.pid(), None);
    }

    #[test]
    fn a_worker_got_ready_waits_for_its_recording_and_zero_ends_it_after() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (warm, setup) = (Warm::new(), setup(dir.path(), "small"));
        let zero = Some(Duration::ZERO);
        warm.prepare(&setup, zero).unwrap();
        let pid = warm.pid();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(warm.pid(), pid, "the person is still talking: the model they asked for stays");
        assert_eq!(warm.transcribe(&setup, zero, &hints(), b"SAY:x").unwrap().text, "x");
        assert!(gone(&warm), "zero minutes: gone once the recording is heard");
    }

    #[test]
    fn a_time_too_long_to_count_is_never_and_the_watch_goes_on() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (warm, setup) = (Warm::new(), setup(dir.path(), "small"));
        // Past what an `Instant` can be moved by: the watch must not panic
        // (in the daemon that would end every terminal, D343).
        warm.prepare(&setup, Some(Duration::MAX)).unwrap();
        assert!(warm.transcribe(&setup, Some(Duration::MAX), &hints(), b"SAY:x").is_ok());
        std::thread::sleep(Duration::from_millis(300));
        assert!(warm.pid().is_some(), "never: kept");
        // The same watch, still there, ends it once the time is short.
        assert!(warm.transcribe(&setup, Some(Duration::from_millis(200)), &hints(), b"SAY:x").is_ok());
        assert!(gone(&warm), "the watch lived through the long time");
    }

    #[test]
    fn a_change_of_settings_keeps_the_worker_it_describes() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (warm, small) = (Warm::new(), setup(dir.path(), "small"));
        warm.prepare(&small, None).unwrap();
        let pid = warm.pid();
        warm.keep_only(Some(&small));
        assert_eq!(warm.pid(), pid, "the worker of the new settings stays");
        warm.keep_only(Some(&setup(dir.path(), "medium")));
        assert_eq!(warm.pid(), None);
    }

    #[test]
    fn a_load_that_stalls_is_stopped_by_a_change_of_settings() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let warm = Warm::new();
        let stalled = setup(dir.path(), "stalled");
        let loading = {
            let (warm, stalled) = (warm.clone(), stalled.clone());
            std::thread::spawn(move || warm.prepare(&stalled, None))
        };
        std::thread::sleep(Duration::from_millis(500));
        let started = Instant::now();
        warm.keep_only(Some(&setup(dir.path(), "small")));
        let stopped = loading.join().unwrap().unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        assert!(matches!(&stopped, Error::Recogniser(said) if said.contains("settings changed")), "{stopped:?}");
        assert_eq!(warm.pid(), None);
        // And the lock it held is free for the new settings.
        assert!(warm.transcribe(&setup(dir.path(), "small"), None, &hints(), b"SAY:x").is_ok());
    }
}
