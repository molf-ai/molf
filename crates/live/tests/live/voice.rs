//! Dictation (V1–V4), end to end: the key opens the microphone, the badge
//! says so, the key again sends the recording to the real service and the
//! text lands in the terminal it was started in. The recorder is a stand-in
//! that plays a fixed recording — three seconds of the Harvard sentences,
//! 16 kHz s16 mono — and the service is Gemini itself, with the key from
//! `GEMINI_API_KEY`. Without the key the test says so and passes: it spends
//! the key's quota, a few seconds of audio each run.

use live::{
    SOON,
    app::{App, Options},
    named, role, wait_until,
};

#[test]
fn voice() {
    let Ok(key) = std::env::var("GEMINI_API_KEY") else {
        eprintln!("voice: skipped, GEMINI_API_KEY is not set");
        return;
    };
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/birch-canoe.raw");
    // Writes the whole recording at once and then holds the stream open
    // until it is terminated, as a recorder does.
    let settings = format!(r#"{{ "voice": {{ "record": ["sh", "-c", "cat {fixture}; exec sleep 100"] }} }}"#);
    let app = App::launch_with(Options {
        env: vec![("GEMINI_API_KEY".into(), key)],
        settings: Some(settings),
        ..Options::default()
    });
    let session = app.front_session();
    // The tty echoes what is pasted; `cat` keeps the shell from running it.
    app.command("clear; cat");

    app.key("ctrl+shift+m");
    app.wait_for(&named(role::BUTTON, "Recording…"), SOON);
    app.key("ctrl+shift+m");
    app.wait_screen(session, "the dictated sentence", |s| s.contains("The birch canoe slid on the smooth planks."));
    wait_until("the badge gone", SOON, || app.all(&named(role::LABEL, "Transcribing…")).is_empty().then_some(()));
}
