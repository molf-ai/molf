//! `Transcribe` (V6, D101): the daemon holds the speech service, and says
//! why when it cannot ask it. The service itself is not called from here —
//! the live layer does that with a key.

mod common;

use common::*;
use molf_proto::*;

/// Voice is off until `daemon.json` says otherwise (V8, D142), and off it
/// answers `Disabled` before a key is looked for.
fn with_voice() -> Daemon {
    let temp = common::temp_dir("molf-t");
    let config = temp.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("daemon.json"), r#"{ "voice": { "enabled": true } }"#).unwrap();
    start_in(temp)
}

#[test]
fn a_disabled_voice_says_so() {
    let daemon = start();
    let peer = connect(&daemon);
    let error = peer.transcribe_error(&molf_voice::wav::wrap(&[0; 3200]));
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
    let error = peer.transcribe_error(&molf_voice::wav::wrap(&[0; 3200]));
    assert_eq!(error.code, ErrorCode::Failed);
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::NoApiKey));
}

#[test]
fn a_recording_longer_than_one_request_carries_is_refused_at_once() {
    let daemon = with_voice();
    let peer = connect(&daemon);
    let error = peer.transcribe_error(&vec![0; molf_voice::MAX_AUDIO_BYTES + 1]);
    assert_eq!(error.voice_failure(), Some(&VoiceFailure::TooLong));
}

/// A recording comes in pieces (D359), and the text is asked for once all
/// of them have: asked early, there is nothing to hear, and the recording
/// is gone; nor is a recording a file.
#[test]
fn a_recording_is_heard_only_whole() {
    let daemon = with_voice();
    let peer = connect(&daemon);
    let begin = |size| match peer.call(Call::AudioBegin { size }) {
        CallResult::AudioBegun { audio } => audio,
        other => panic!("begin: {other:?}"),
    };
    let audio = begin(8);
    peer.ok(Call::FileChunk { file: audio, offset: 0, data: vec![0; 4] });
    assert_eq!(peer.error(Call::Transcribe { audio }).code, ErrorCode::Failed, "half of it");
    assert_eq!(peer.error(Call::Transcribe { audio }).code, ErrorCode::Failed, "gone with the call");

    let audio = begin(4);
    assert_eq!(peer.error(Call::FileChunk { file: audio, offset: 0, data: vec![0; 5] }).code, ErrorCode::Failed);
    let audio = begin(4);
    peer.ok(Call::FileChunk { file: audio, offset: 0, data: vec![0; 4] });
    assert_eq!(peer.error(Call::FileEnd { file: audio }).code, ErrorCode::Failed, "not a file");
}

/// A connection holds only so many recordings at once: one begun beyond
/// that takes the place of the oldest, whose pieces find nothing.
#[test]
fn recordings_begun_and_never_ended_do_not_pile_up() {
    let daemon = with_voice();
    let peer = connect(&daemon);
    let begin = || match peer.call(Call::AudioBegin { size: 8 }) {
        CallResult::AudioBegun { audio } => audio,
        other => panic!("begin: {other:?}"),
    };
    let (first, second, third) = (begin(), begin(), begin());
    assert_eq!(peer.error(Call::FileChunk { file: first, offset: 0, data: vec![0; 4] }).code, ErrorCode::Failed);
    peer.ok(Call::FileChunk { file: second, offset: 0, data: vec![0; 4] });
    peer.ok(Call::FileChunk { file: third, offset: 0, data: vec![0; 4] });

    // Another connection's numbers are its own: this one's name nothing there.
    let other = connect(&daemon);
    assert_eq!(other.error(Call::FileChunk { file: third, offset: 0, data: vec![0; 4] }).code, ErrorCode::Failed);
    other.ok(Call::FileCancel { file: third });
    peer.ok(Call::FileChunk { file: third, offset: 4, data: vec![0; 4] });
}
