//! The recorder: an external command that writes raw PCM to its stdout until
//! it is terminated (V3).
//!
//! A process rather than a library. The alternative, `cpal`, links ALSA on
//! Linux and CoreAudio on macOS into the window process and brings the
//! device's quirks into it; a command keeps the audio stack out of the window,
//! costs nothing to build, and is a knob — `pw-record`, `arecord`, `ffmpeg`,
//! `sox` all write the same bytes to a pipe. The contract is the bytes:
//! signed 16-bit little-endian, mono, `SAMPLE_RATE`.

use std::{
    io::Read,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{Error, MAX_AUDIO_BYTES};

/// A recording in progress. Dropping it without `stop` or `abort` kills the
/// process and throws the audio away.
pub struct Recorder {
    child: Child,
    /// Drains stdout for as long as the process writes: a pipe nobody reads
    /// fills in a second, and the recorder then blocks with the device open.
    /// Taken at `stop`; `Option` only because `Drop` forbids moving out.
    audio: Option<JoinHandle<Vec<u8>>>,
    stderr: Option<JoinHandle<String>>,
    level: Level,
    /// Set before this side ends the process, so that the reader tells an
    /// end it caused from one the recorder chose.
    stopping: Arc<AtomicBool>,
}

/// How loud the microphone is right now, for a meter (V5): the RMS of the
/// last stretch the recorder wrote, 0.0–1.0 of full scale.
///
/// Taken from the bytes already read rather than asked of the recorder: the
/// contract is a pipe of PCM (V3), and any recorder that honours it gets a
/// meter for nothing. An `f32` in an atomic, because the reader thread writes
/// it on every read and the window reads it on every frame; a lock would make
/// either wait for the other.
#[derive(Clone, Default)]
pub struct Level(Arc<AtomicU32>);

impl Level {
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    fn set(&self, value: f32) {
        self.0.store(value.to_bits(), Ordering::Relaxed);
    }
}

/// How much is read at a time, and so how often the level moves: 50 ms of
/// audio. A bigger read would make the meter lag behind the voice.
const CHUNK: usize = (crate::SAMPLE_RATE as usize / 20) * 2;

/// The RMS of whole samples in `bytes`, 0.0–1.0.
fn rms(bytes: &[u8]) -> f32 {
    let samples = bytes.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0);
    let (sum, count) = samples.fold((0.0, 0usize), |(sum, count), sample| (sum + sample * sample, count + 1));
    if count == 0 { 0.0 } else { (sum / count as f32).sqrt() }
}

/// How long a recorder gets to close its stream after SIGTERM before it is
/// killed. pw-record and arecord leave within milliseconds.
const GRACE: Duration = Duration::from_secs(2);

impl Recorder {
    /// Start `command` — the program and its arguments as one list, as
    /// `voice.record` gives it.
    ///
    /// `ended` is called, from the reader thread, when the recorder closes
    /// its output on its own — a device unplugged, a sound server
    /// restarted, `pw-record -n` done — and never after `stop` or `abort`:
    /// those the owner knows of already. Without it a recorder that left
    /// mid-way went unnoticed until the person said "stop", having spoken
    /// into nothing all along; with it the owner ends the recording then,
    /// the same way a stop would.
    pub fn start(command: &[String], ended: impl FnOnce() + Send + 'static) -> Result<Recorder, Error> {
        let (program, args) =
            command.split_first().ok_or_else(|| Error::RecorderStart("the command is empty".into()))?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| Error::RecorderStart(format!("{program}: {error}")))?;
        let mut stdout = child.stdout.take().expect("piped above");
        let mut stderr = child.stderr.take().expect("piped above");
        let level = Level::default();
        let meter = level.clone();
        let stopping = Arc::new(AtomicBool::new(false));
        let stopped_by_owner = stopping.clone();
        let audio = thread::Builder::new()
            .name("molf-voice-audio".into())
            .spawn(move || {
                // Read past the cap rather than stop at it: a reader that
                // stops leaves the pipe full and the recorder blocked, and the
                // length is refused at `stop` with a message, not by silence.
                let mut bytes = Vec::new();
                let mut chunk = [0u8; CHUNK];
                loop {
                    match stdout.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(read) => {
                            // From the start of the sample the new bytes
                            // complete: a read may split one in two.
                            let from = bytes.len() & !1;
                            bytes.extend_from_slice(&chunk[..read]);
                            meter.set(rms(&bytes[from..]));
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
                meter.set(0.0);
                if !stopped_by_owner.load(Ordering::SeqCst) {
                    ended();
                }
                bytes
            })
            .map_err(|error| Error::RecorderStart(error.to_string()))?;
        let stderr = thread::Builder::new()
            .name("molf-voice-stderr".into())
            .spawn(move || {
                let mut text = String::new();
                let _ = stderr.read_to_string(&mut text);
                text
            })
            .map_err(|error| Error::RecorderStart(error.to_string()))?;
        Ok(Recorder { child, audio: Some(audio), stderr: Some(stderr), level, stopping })
    }

    /// The meter, to be read while the recording goes on.
    pub fn level(&self) -> Level {
        self.level.clone()
    }

    /// Stop the recorder and take what it wrote. Blocks until the process has
    /// closed its output, so it belongs on a thread of its own.
    pub fn stop(mut self) -> Result<Vec<u8>, Error> {
        // Whether it was still there to be stopped: a recorder that left on
        // its own has something to say on stderr, and no audio worth sending.
        let exited_early = matches!(self.child.try_wait(), Ok(Some(_)));
        let status = self.terminate();
        let bytes = self.audio.take().and_then(|audio| audio.join().ok()).unwrap_or_default();
        let said = self.stderr.take().and_then(|stderr| stderr.join().ok()).unwrap_or_default();
        if exited_early && (bytes.is_empty() || !status.success()) {
            let said = said.trim();
            let detail = if said.is_empty() { status.to_string() } else { said.to_string() };
            return Err(Error::RecorderExited(detail));
        }
        if bytes.len() > MAX_AUDIO_BYTES {
            return Err(Error::TooLong);
        }
        Ok(bytes)
    }

    /// Stop and discard.
    pub fn abort(mut self) {
        self.terminate();
        // The reader ends with the pipe; waiting for it leaves the meter at
        // silence rather than at the last word.
        if let Some(audio) = self.audio.take() {
            let _ = audio.join();
        }
    }

    /// SIGTERM, a grace period, then SIGKILL; always reaps the process.
    fn terminate(&mut self) -> std::process::ExitStatus {
        self.stopping.store(true, Ordering::SeqCst);
        // SAFETY: the pid is of a child this process spawned and has not
        // reaped — `Child` holds it until `wait` — so it names that process.
        unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
        let deadline = Instant::now() + GRACE;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return status,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                _ => break,
            }
        }
        let _ = self.child.kill();
        self.child.wait().unwrap_or_default()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // Already reaped by `terminate` in the normal paths; this is the
        // recording dropped mid-way, which must not leave a microphone open.
        if matches!(self.child.try_wait(), Ok(None)) {
            self.stopping.store(true, Ordering::SeqCst);
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), script.into()]
    }

    #[test]
    fn stop_takes_what_was_written_and_ends_the_process() {
        // Writes a header at once, then holds the pipe open until told to go.
        let recorder = Recorder::start(&sh("printf abc; exec sleep 100"), || {}).unwrap();
        thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        let bytes = recorder.stop().unwrap();
        assert!(started.elapsed() < GRACE, "SIGTERM was enough");
        assert_eq!(bytes, b"abc");
    }

    #[test]
    fn a_recorder_that_ignores_sigterm_is_killed_after_the_grace_period() {
        let recorder = Recorder::start(&sh("trap '' TERM; printf x; while :; do sleep 1; done"), || {}).unwrap();
        thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        let bytes = recorder.stop().unwrap();
        assert!(started.elapsed() >= GRACE);
        assert_eq!(bytes, b"x");
    }

    #[test]
    fn a_recorder_that_fails_at_once_says_why() {
        let recorder = Recorder::start(&sh("echo 'no such device' >&2; exit 3"), || {}).unwrap();
        thread::sleep(Duration::from_millis(200));
        assert_eq!(recorder.stop(), Err(Error::RecorderExited("no such device".into())));
    }

    #[test]
    fn a_recorder_that_fails_silently_is_named_by_its_status() {
        let recorder = Recorder::start(&sh("exit 3"), || {}).unwrap();
        thread::sleep(Duration::from_millis(200));
        assert_eq!(recorder.stop(), Err(Error::RecorderExited("exit status: 3".into())));
    }

    #[test]
    fn a_recorder_that_finished_by_itself_with_audio_is_fine() {
        // `pw-record -n COUNT` stops after so many samples: still a recording.
        let recorder = Recorder::start(&sh("printf audio"), || {}).unwrap();
        thread::sleep(Duration::from_millis(200));
        assert_eq!(recorder.stop().unwrap(), b"audio");
    }

    /// A recorder that leaves mid-way says so at once, not at the next "stop".
    #[test]
    fn a_recorder_that_leaves_on_its_own_is_heard_of() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let recorder = Recorder::start(&sh("printf x; sleep 0.2; echo 'device gone' >&2; exit 1"), move || {
            let _ = sender.send(());
        })
        .unwrap();
        receiver.recv_timeout(Duration::from_secs(2)).expect("the end is heard of before any stop");
        assert_eq!(recorder.stop(), Err(Error::RecorderExited("device gone".into())));
    }

    /// An end the owner caused is not news to the owner.
    #[test]
    fn a_stop_or_an_abort_is_not_reported_as_the_recorder_leaving() {
        for abort in [false, true] {
            let (sender, receiver) = std::sync::mpsc::channel();
            let recorder = Recorder::start(&sh("printf x; exec sleep 100"), move || {
                let _ = sender.send(());
            })
            .unwrap();
            thread::sleep(Duration::from_millis(100));
            if abort {
                recorder.abort();
            } else {
                recorder.stop().unwrap();
            }
            assert!(receiver.recv_timeout(Duration::from_millis(300)).is_err(), "abort: {abort}");
        }
    }

    #[test]
    fn a_missing_program_and_an_empty_command_fail_at_start() {
        assert!(matches!(Recorder::start(&["/nonexistent/recorder".to_string()], || {}), Err(Error::RecorderStart(_))));
        assert_eq!(Recorder::start(&[], || {}).err(), Some(Error::RecorderStart("the command is empty".into())));
    }

    #[test]
    fn the_level_follows_what_the_recorder_writes() {
        assert_eq!(rms(&[]), 0.0);
        // Full scale either way is 1.0; a square wave's RMS is its amplitude.
        let loud: Vec<u8> = [i16::MAX, i16::MIN].iter().cycle().take(800).flat_map(|s| s.to_le_bytes()).collect();
        assert!((rms(&loud) - 1.0).abs() < 1e-3);
        // Half a sample at the end is not a sample.
        assert_eq!(rms(&[0, 0, 0xff]), 0.0);

        // Loud bytes, then the pipe held open: the meter shows them.
        let recorder =
            Recorder::start(&sh("printf '\\377\\177\\000\\200%.0s' $(seq 400); exec sleep 100"), || {}).unwrap();
        let level = recorder.level();
        let deadline = Instant::now() + Duration::from_secs(2);
        while level.get() < 0.5 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(level.get() > 0.9, "level {}", level.get());
        recorder.abort();
        assert_eq!(level.get(), 0.0, "a closed pipe reads as silence");
    }

    #[test]
    fn too_much_audio_is_refused_not_truncated() {
        let recorder = Recorder::start(&sh("head -c 15000000 /dev/zero"), || {}).unwrap();
        thread::sleep(Duration::from_millis(500));
        assert_eq!(recorder.stop(), Err(Error::TooLong));
    }
}
