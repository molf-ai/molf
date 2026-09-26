//! `Transcribe` (V6, D101): the daemon holds the speech service, and says
//! why when it cannot ask it. The service itself is not called from here —
//! the live layer does that with a key.

mod common;

use common::*;
use molf_proto::*;

/// Voice is off until `daemon.json` says otherwise (V8, D142), and off it
/// answers `Disabled` before a key is looked for.
fn with_voice() -> Daemon {
    let temp = tempfile::Builder::new().prefix("molf-t").tempdir_in("/tmp").expect("temp dir");
    let config = temp.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("daemon.json"), r#"{ "voice": { "enabled": true } }"#).unwrap();
    start_in(temp)
}

#[test]
fn a_disabled_voice_says_so() {
    let daemon = start();
    let peer = connect(&daemon);
    let error = peer.error(Call::Transcribe { audio: molf_voice::wav::wrap(&[0; 3200]) });
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::Disabled));
}

#[test]
fn without_a_key_the_daemon_says_so_instead_of_asking() {
    // The environment of a test binary is shared: with a key in it the
    // daemon would go to the service, which this test must not.
    if std::env::var_os(molf_voice::gemini::API_KEY_VARIABLE).is_some() {
        eprintln!("skipped: GEMINI_API_KEY is set");
        return;
    }
    let daemon = with_voice();
    let peer = connect(&daemon);
    let error = peer.error(Call::Transcribe { audio: molf_voice::wav::wrap(&[0; 3200]) });
    assert_eq!(error.code, ErrorCode::Failed);
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::NoApiKey));
}

#[test]
fn a_recording_longer_than_one_request_carries_is_refused_at_once() {
    let daemon = with_voice();
    let peer = connect(&daemon);
    let error = peer.error(Call::Transcribe { audio: vec![0; molf_voice::MAX_AUDIO_BYTES + 1] });
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::TooLong));
}
