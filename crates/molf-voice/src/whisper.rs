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
    io::{BufRead as _, BufReader, Write as _},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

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

/// How long a recording may take beyond twice its own length: a large model
/// on a processor is about as fast as speech, on a GPU twenty times faster.
const SLACK: Duration = Duration::from_secs(60);

/// How often an idle worker is looked at when nothing sooner is due.
const LOOK: Duration = Duration::from_secs(60);

/// The lines of the helper's standard error kept for a message: the end of
/// a Python traceback is the exception.
const TAIL: usize = 12;

/// Writes the helper into `dir` unless this build's is there already, and
/// says where it is.
pub fn install(dir: &Path) -> std::io::Result<PathBuf> {
    let path = dir.join("transcribe.py");
    if std::fs::read_to_string(&path).is_ok_and(|there| there == HELPER) {
        return Ok(path);
    }
    std::fs::create_dir_all(dir)?;
    // Through another name: a worker starting meanwhile reads the old file
    // or this one, never half of it.
    let next = dir.join(".transcribe.py.next");
    std::fs::write(&next, HELPER)?;
    std::fs::rename(&next, &path)?;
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

impl Warm {
    pub fn new() -> Arc<Warm> {
        Self::with_limits(LOAD, SLACK)
    }

    /// With other waits than a person's: for tests that cannot wait minutes.
    pub fn with_limits(load: Duration, slack: Duration) -> Arc<Warm> {
        Arc::new_cyclic(|me| Warm { slot: Mutex::default(), changed: Condvar::new(), load, slack, me: me.clone() })
    }

    /// The worker for `setup` — started unless it runs — once its model is
    /// loaded. `idle` is how long it may then do nothing before it is ended.
    pub fn prepare(&self, setup: &Setup, idle: Option<Duration>) -> Result<Ready, Error> {
        let mut slot = self.lock();
        slot.idle = idle;
        let worker = self.ensure(&mut slot, setup)?;
        worker.used = Instant::now();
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
                    return Ok(transcript);
                }
                Err(Run::Refused(said)) => {
                    worker.used = Instant::now();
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
        if self.lock().worker.take().is_some() {
            tracing::info!("the recogniser was ended");
            self.changed.notify_all();
        }
    }

    /// The worker's process, while there is one.
    pub fn pid(&self) -> Option<u32> {
        self.lock().worker.as_ref().map(|worker| worker.process.0.id())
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
            slot.worker = Some(Worker::start(setup, self.load)?);
            self.watch(slot);
        }
        Ok(slot.worker.as_mut().expect("started above"))
    }

    /// A thread that ends the worker once it has been idle long enough,
    /// and ends itself with the worker. It holds the `Warm` while a worker
    /// lives, and lets it go with the worker.
    fn watch(&self, slot: &mut Slot) {
        if slot.watched {
            return;
        }
        let me = self.me.clone();
        let spawned = std::thread::Builder::new().name("whisper-idle".into()).spawn(move || {
            let Some(warm) = me.upgrade() else { return };
            let mut slot = warm.lock();
            loop {
                let Some(worker) = &slot.worker else {
                    slot.watched = false;
                    return;
                };
                let wait = match slot.idle {
                    None => LOOK,
                    Some(idle) => match (worker.used + idle).checked_duration_since(Instant::now()) {
                        Some(left) if !left.is_zero() => left.min(LOOK),
                        _ => {
                            tracing::info!(idle = ?idle, "the recogniser was idle; its model leaves memory");
                            slot.worker = None;
                            slot.watched = false;
                            return;
                        }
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
/// memory.
struct Process(Child);

/// How long a worker whose input was closed is given to leave on its own.
/// Python then shuts down as it should — CUDA's context, the children of
/// its libraries — where a kill leaves those to complain in the log.
const GRACE: Duration = Duration::from_secs(2);

impl Drop for Process {
    fn drop(&mut self) {
        // Its input is closed by now (`Worker` drops the pipe first): an
        // idle helper reads the end and leaves.
        let until = Instant::now() + GRACE;
        while matches!(self.0.try_wait(), Ok(None)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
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
    fn start(setup: &Setup, load: Duration) -> Result<Worker, Error> {
        let command = setup.command();
        let shown = setup.shown();
        let started = Instant::now();
        let mut child = Command::new(&command[0])
            .args(&command[1..])
            .arg(&setup.helper)
            .args(["--model", &setup.model, "--device", &setup.device, "--compute-type", &setup.compute_type])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| Error::NoPython { command: shown.clone(), message: error.to_string() })?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let process = Process(child);
        let (Some(stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
            return Err(Error::Recogniser("no pipes to the recogniser".into()));
        };

        let (sender, lines) = mpsc::channel();
        let reader = std::thread::Builder::new().name("whisper-out".into()).spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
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
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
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
            process,
        };
        let first = match worker.lines.recv_timeout(load) {
            Ok(first) => first,
            Err(RecvTimeoutError::Timeout) => {
                return Err(Error::Recogniser(format!(
                    "{} was not loaded after {} minutes",
                    setup.model,
                    load.as_secs() / 60
                )));
            }
            // It ended before it said a word: not a Python, a Python too
            // old for the helper, a command that is not one.
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::Recogniser(format!("{shown} ended before loading: {}", worker.ended())));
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
        matches!(self.process.0.try_wait(), Ok(None))
    }

    fn run(&mut self, hints: &Hints, audio: &[u8], slack: Duration) -> Result<Transcript, Run> {
        self.next += 1;
        let id = self.next;
        let header = json!({
            "id": id,
            "bytes": audio.len(),
            "language": hints.language,
            "prompt": hints.prompt,
            "hotwords": (!hints.hotwords.is_empty()).then(|| hints.hotwords.join(", ")),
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
        // Twice the recording's length at 32 KB a second: the WAV the
        // window sends. A compressed file is longer than its bytes say,
        // and the slack is for that too.
        let limit = slack + Duration::from_secs_f64(audio.len() as f64 / 32_000.0 * 2.0);
        let deadline = started + limit;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = match self.lines.recv_timeout(left) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => {
                    return Err(Run::Gone(format!("no answer after {} seconds", limit.as_secs())));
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
        let _ = self.process.0.kill();
        let status = self.process.0.wait().map(|status| status.to_string()).ok();
        // Its standard error is read on a thread: give it a moment to
        // reach the end.
        let until = Instant::now() + Duration::from_secs(1);
        while !self.closed.load(Ordering::Acquire) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let tail = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        let last: Vec<&str> =
            tail.iter().map(|line| line.trim()).filter(|line| !line.is_empty()).rev().take(2).collect();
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
        assert_eq!(heard.text, "Hello | ru | Claude, worktree. | flof, opolelink");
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

    #[test]
    fn another_model_is_another_worker_and_an_idle_one_leaves() {
        if !python() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let warm = Warm::new();
        warm.prepare(&setup(dir.path(), "small"), None).unwrap();
        let first = warm.pid().unwrap();
        let ready = warm.prepare(&setup(dir.path(), "medium"), Some(Duration::from_millis(300))).unwrap();
        assert_eq!(ready.model, "medium");
        let second = warm.pid().unwrap();
        assert_ne!(first, second);
        let until = Instant::now() + Duration::from_secs(5);
        while warm.pid().is_some() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(warm.pid(), None, "idle past its time: ended");
        // And back on the next use.
        assert!(warm.transcribe(&setup(dir.path(), "medium"), None, &hints(), b"SAY:x").is_ok());
        warm.unload();
        assert_eq!(warm.pid(), None);
    }
}
