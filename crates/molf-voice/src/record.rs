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
}

/// How long a recorder gets to close its stream after SIGTERM before it is
/// killed. pw-record and arecord leave within milliseconds.
const GRACE: Duration = Duration::from_secs(2);

impl Recorder {
    /// Start `command` — the program and its arguments as one list, as
    /// `voice.record` gives it.
    pub fn start(command: &[String]) -> Result<Recorder, Error> {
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
        let audio = thread::Builder::new()
            .name("molf-voice-audio".into())
            .spawn(move || {
                // Read past the cap rather than stop at it: a reader that
                // stops leaves the pipe full and the recorder blocked, and the
                // length is refused at `stop` with a message, not by silence.
                let mut bytes = Vec::new();
                let _ = stdout.read_to_end(&mut bytes);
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
        Ok(Recorder { child, audio: Some(audio), stderr: Some(stderr) })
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
    }

    /// SIGTERM, a grace period, then SIGKILL; always reaps the process.
    fn terminate(&mut self) -> std::process::ExitStatus {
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
        let recorder = Recorder::start(&sh("printf abc; exec sleep 100")).unwrap();
        thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        let bytes = recorder.stop().unwrap();
        assert!(started.elapsed() < GRACE, "SIGTERM was enough");
        assert_eq!(bytes, b"abc");
    }

    #[test]
    fn a_recorder_that_ignores_sigterm_is_killed_after_the_grace_period() {
        let recorder = Recorder::start(&sh("trap '' TERM; printf x; while :; do sleep 1; done")).unwrap();
        thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        let bytes = recorder.stop().unwrap();
        assert!(started.elapsed() >= GRACE);
        assert_eq!(bytes, b"x");
    }

    #[test]
    fn a_recorder_that_fails_at_once_says_why() {
        let recorder = Recorder::start(&sh("echo 'no such device' >&2; exit 3")).unwrap();
        thread::sleep(Duration::from_millis(200));
        assert_eq!(recorder.stop(), Err(Error::RecorderExited("no such device".into())));
    }

    #[test]
    fn a_recorder_that_fails_silently_is_named_by_its_status() {
        let recorder = Recorder::start(&sh("exit 3")).unwrap();
        thread::sleep(Duration::from_millis(200));
        assert_eq!(recorder.stop(), Err(Error::RecorderExited("exit status: 3".into())));
    }

    #[test]
    fn a_recorder_that_finished_by_itself_with_audio_is_fine() {
        // `pw-record -n COUNT` stops after so many samples: still a recording.
        let recorder = Recorder::start(&sh("printf audio")).unwrap();
        thread::sleep(Duration::from_millis(200));
        assert_eq!(recorder.stop().unwrap(), b"audio");
    }

    #[test]
    fn a_missing_program_and_an_empty_command_fail_at_start() {
        assert!(matches!(Recorder::start(&["/nonexistent/recorder".to_string()]), Err(Error::RecorderStart(_))));
        assert_eq!(Recorder::start(&[]).err(), Some(Error::RecorderStart("the command is empty".into())));
    }

    #[test]
    fn too_much_audio_is_refused_not_truncated() {
        let recorder = Recorder::start(&sh("head -c 15000000 /dev/zero")).unwrap();
        thread::sleep(Duration::from_millis(500));
        assert_eq!(recorder.stop(), Err(Error::TooLong));
    }
}
