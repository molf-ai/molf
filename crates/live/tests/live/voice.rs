//! Dictation (V1–V5), end to end: the key opens the microphone, the
//! pill says so, the key again sends the recording to the real service and the
//! text lands in the terminal it was started in.
//!
//! The microphone is a real PipeWire source — a virtual one this test makes
//! and plays three seconds of the Harvard sentences into — and the window
//! reaches it through its real audio path, pointed there by `PIPEWIRE_NODE`
//! so that the machine's own default microphone is left alone. The service
//! is Gemini itself, with the key from `GEMINI_API_KEY`. Without the key, or
//! without PipeWire's tools, the test says so and passes: it spends the
//! key's quota, a few seconds of audio each run.

use std::{
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use live::{
    SOON,
    app::{App, Options},
    named, role, wait_until,
};

/// A virtual microphone for as long as it lives: a loopback whose sink end
/// takes what is played into it and whose source end is a microphone.
struct VirtualMicrophone {
    loopback: Child,
    name: String,
}

impl VirtualMicrophone {
    fn new() -> Option<VirtualMicrophone> {
        let name = format!("molf-live-mic-{}", std::process::id());
        let loopback = Command::new("pw-loopback")
            .arg("--name")
            .arg(&name)
            .arg(format!("--capture-props=media.class=Audio/Sink node.name={name}-in audio.position=[MONO]"))
            .arg(format!("--playback-props=media.class=Audio/Source node.name={name} audio.position=[MONO]"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let microphone = VirtualMicrophone { loopback, name };
        // The nodes appear a moment after the process starts.
        let deadline = Instant::now() + SOON;
        while Instant::now() < deadline {
            let listed = Command::new("pw-cli").args(["ls", "Node"]).output().ok()?;
            if String::from_utf8_lossy(&listed.stdout).contains(&format!("\"{}\"", microphone.name)) {
                return Some(microphone);
            }
            thread::sleep(Duration::from_millis(50));
        }
        None
    }

    /// Plays `raw` — s16le mono 16 kHz — into the microphone, to the end.
    fn say(&self, raw: &str) {
        let status = Command::new("pw-cat")
            .arg("--playback")
            // WirePlumber would give the stream the volume it remembers for
            // `pw-cat`, which on a desktop can be anything, down to a whisper.
            .args(["-P", "{ state.restore-props=false }"])
            .args(["--target", &format!("{}-in", self.name)])
            .args(["--rate", "16000", "--channels", "1", "--format", "s16", "--raw", raw])
            .status()
            .expect("pw-cat runs");
        assert!(status.success(), "pw-cat: {status}");
    }
}

impl Drop for VirtualMicrophone {
    fn drop(&mut self) {
        let _ = self.loopback.kill();
        let _ = self.loopback.wait();
    }
}

#[test]
fn voice() {
    let Ok(key) = std::env::var("GEMINI_API_KEY") else {
        eprintln!("voice: skipped, GEMINI_API_KEY is not set");
        return;
    };
    let Some(microphone) = VirtualMicrophone::new() else {
        eprintln!("voice: skipped, no PipeWire to make a microphone in (pw-loopback, pw-cli, pw-cat)");
        return;
    };
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/birch-canoe.raw");
    let app = App::launch_with(Options {
        env: vec![("GEMINI_API_KEY".into(), key), ("PIPEWIRE_NODE".into(), microphone.name.clone())],
        ..Options::default()
    });
    let session = app.front_session();
    // The tty echoes what is pasted; `cat` keeps the shell from running it.
    app.command("clear; cat");

    app.key("ctrl+q");
    app.wait_for(&named(role::BUTTON, "Stop and paste here"), SOON);
    microphone.say(fixture);
    app.key("ctrl+q");
    app.wait_screen(session, "the dictated sentence", |s| s.contains("The birch canoe slid on the smooth planks."));
    wait_until("the badge gone", SOON, || app.all(&named(role::LABEL, "Transcribing…")).is_empty().then_some(()));
}
