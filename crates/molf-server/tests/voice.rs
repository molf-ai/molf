//! `Transcribe` (V6, D101): the daemon holds the speech service, and says
//! why when it cannot ask it. Google's service is not called from here —
//! the live layer does that with a key. The local recogniser (D385) is:
//! the real helper, run by the daemon, against a stub of faster-whisper
//! that answers from the recording's bytes.

mod common;

use common::*;
use molf_proto::*;

/// Voice is off until `daemon.json` says otherwise (V8, D142), and off it
/// answers `Disabled` before a key is looked for.
fn with_voice() -> Daemon {
    with_daemon_json(r#"{ "voice": { "enabled": true } }"#)
}

fn with_daemon_json(text: &str) -> Daemon {
    let temp = common::temp_dir("molf-t");
    let config = temp.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("daemon.json"), text).unwrap();
    start_in(temp)
}

#[test]
fn a_disabled_voice_says_so() {
    let daemon = start();
    let peer = connect(&daemon);
    let error = peer.error(Call::Transcribe { audio: molf_voice::wav::wrap(&[0; 3200]) });
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::Disabled));
    let error = peer.error(Call::PrepareTranscribe);
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::Disabled));
}

#[test]
fn without_a_key_the_daemon_says_so_instead_of_asking() {
    // The environment of a test binary is shared: with a key in it the
    // daemon would go to the service, which this test must not.
    if std::env::var_os(molf_voice::API_KEY_VARIABLE).is_some() {
        eprintln!("skipped: GEMINI_API_KEY is set");
        return;
    }
    let daemon = with_voice();
    let peer = connect(&daemon);
    let error = peer.error(Call::Transcribe { audio: molf_voice::wav::wrap(&[0; 3200]) });
    assert_eq!(error.code, ErrorCode::Failed);
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::NoApiKey));
    // Known before a recording, not after (D387).
    let error = peer.error(Call::PrepareTranscribe);
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::NoApiKey));
}

#[test]
fn a_recording_longer_than_one_request_carries_is_refused_at_once() {
    let daemon = with_voice();
    let peer = connect(&daemon);
    let error = peer.error(Call::Transcribe { audio: vec![0; molf_voice::MAX_AUDIO_BYTES + 1] });
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::TooLong));
}

/// The stub faster-whisper beside the helper (`molf-voice/whisper/stub`).
#[cfg(unix)]
const STUB: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../molf-voice/whisper/stub");

/// Whether this machine has a Python for the helper; without one the
/// tests of the local recogniser say so and pass.
#[cfg(unix)]
fn python() -> bool {
    let there = std::process::Command::new("python3").arg("--version").output().is_ok_and(|o| o.status.success());
    if !there {
        eprintln!("skipped: no python3");
    }
    there
}

/// A daemon whose voice is whisper, run by `command`.
#[cfg(unix)]
fn with_whisper(command: serde_json::Value) -> Daemon {
    let json = serde_json::json!({ "voice": {
        "enabled": true,
        "provider": "whisper",
        "vocabulary": ["flof", "opolelink"],
        "whisper": { "command": command, "model": "small", "language": "ru", "prompt": "Claude, worktree." },
    }});
    with_daemon_json(&json.to_string())
}

#[cfg(unix)]
fn text(result: CallResult) -> String {
    match result {
        CallResult::Text { text } => text,
        other => panic!("no text: {other:?}"),
    }
}

#[cfg(unix)]
fn stubbed() -> serde_json::Value {
    // `-S`: no site-packages, so a faster-whisper installed here is never
    // the one under test.
    // `-B`: no bytecode written into the source tree.
    serde_json::json!(["env", format!("PYTHONPATH={STUB}"), "python3", "-S", "-B"])
}

/// D385, D387: whisper on the daemon's own machine — ready on request,
/// and the text back to whoever asked, with the language, the prompt and
/// the vocabulary of daemon.json. The worker stays for the next one.
#[cfg(unix)]
#[test]
fn whisper_hears_on_this_host_and_the_text_comes_back_to_the_caller() {
    if !python() {
        return;
    }
    let daemon = with_whisper(stubbed());
    let peer = connect(&daemon);
    let CallResult::TranscribeReady { model, device, compute_type } = peer.call(Call::PrepareTranscribe) else {
        panic!("not ready")
    };
    assert_eq!((model.as_str(), device.as_deref(), compute_type.as_deref()), ("small", Some("cpu"), Some("int8")));
    assert!(daemon.dirs.state.join("whisper/transcribe.py").is_file(), "the helper beside the state");
    let pid = daemon.hub.whisper_pid().expect("loaded");
    let heard = text(peer.call(Call::Transcribe { audio: "ECHO:Привет".as_bytes().to_vec() }));
    // The prompt's terms are hotwords too: whisper reads the prompt before
    // the first 30 seconds only, and hotwords before every window.
    assert_eq!(heard, "Привет | ru | Claude, worktree. | Claude, worktree, flof, opolelink.");
    // Another client, the same worker.
    let other = connect(&daemon);
    assert_eq!(text(other.call(Call::Transcribe { audio: "SAY:ещё".as_bytes().to_vec() })), "ещё");
    assert_eq!(daemon.hub.whisper_pid(), Some(pid));

    // Back to Gemini in daemon.json: the model leaves memory at once.
    std::fs::write(daemon.dirs.daemon_file(), r#"{ "voice": { "enabled": true } }"#).unwrap();
    assert!(until(|| daemon.hub.whisper_pid().is_none()), "unloaded when no longer the provider");
}

/// D386: what is missing is said by name — the Python that could not be
/// started, the Python without faster-whisper — before any recording.
#[cfg(unix)]
#[test]
fn whisper_says_which_python_and_what_it_lacks() {
    if !python() {
        return;
    }
    let daemon = with_whisper(serde_json::json!("/nonexistent/python3"));
    let peer = connect(&daemon);
    let error = peer.error(Call::PrepareTranscribe);
    assert!(
        matches!(error.voice_failure(), Some(VoiceFailure::NoPython { command, .. }) if command == "/nonexistent/python3"),
        "{error:?}"
    );
    let error = peer.error(Call::Transcribe { audio: b"SAY:x".to_vec() });
    assert!(matches!(error.voice_failure(), Some(VoiceFailure::NoPython { .. })), "{error:?}");

    let daemon = with_whisper(serde_json::json!(["python3", "-S"]));
    let peer = connect(&daemon);
    let error = peer.error(Call::Transcribe { audio: b"SAY:x".to_vec() });
    assert!(
        matches!(error.voice_failure(), Some(VoiceFailure::NoWhisper { command, message })
            if command == "python3 -S" && message.contains("faster_whisper")),
        "{error:?}"
    );
}

/// A recording the recogniser cannot read is that recording's failure,
/// said in its words; the next one is heard.
#[cfg(unix)]
#[test]
fn a_recording_whisper_cannot_read_is_its_own_failure() {
    if !python() {
        return;
    }
    let daemon = with_whisper(stubbed());
    let peer = connect(&daemon);
    let error = peer.error(Call::Transcribe { audio: b"FAIL".to_vec() });
    assert_eq!(
        error.voice_failure(),
        Some(&VoiceFailure::Recogniser { message: "ValueError: Invalid data found when processing input".into() })
    );
    assert_eq!(text(peer.call(Call::Transcribe { audio: b"SAY:ok".to_vec() })), "ok");
}
