//! `Transcribe` and `PrepareTranscribe`: the recording goes to the speech
//! service on a thread of its own, and the answer comes back through the
//! outbox (V6, V8). Gemini is one request per recording; whisper is the
//! hub's warm worker (D385), at which recordings from every client take
//! turns.

use std::{sync::Arc, time::Duration};

use molf_platform::Dirs;
use molf_proto::{CallError, CallResult, VoiceFailure};
use molf_settings::daemon::{Voice, VoiceProvider};
use molf_voice::whisper::{Hints, Setup, Warm};

use super::Connection;
use crate::{contain::contain, hub::Hub};

/// The request `voice` describes, with the key from the environment when
/// the section leaves it null. Translated here: the settings are the
/// daemon's, and `molf-voice` does not know them.
fn transcription(voice: &Voice) -> Result<molf_voice::gemini::Request, molf_voice::Error> {
    use molf_settings::daemon::VoiceMode;
    use molf_voice::gemini::{Mode, Request, api_key};
    Ok(Request {
        api_key: api_key(voice.gemini.api_key.as_deref())?,
        model: voice.gemini.model.clone(),
        mode: match voice.mode {
            VoiceMode::Smart => Mode::Smart,
            VoiceMode::Verbatim => Mode::Verbatim,
        },
        languages: voice.languages.clone(),
        vocabulary: voice.vocabulary.clone(),
    })
}

/// The worker `voice.whisper` describes, with the helper written next to
/// the daemon's state — this build's, so a helper an older daemon left is
/// replaced — and how long it may idle.
pub(crate) fn whisper_setup(dirs: &Dirs, voice: &Voice) -> Result<(Setup, Option<Duration>), molf_voice::Error> {
    let helper = molf_voice::whisper::install(&dirs.state.join("whisper"))
        .map_err(|error| molf_voice::Error::Recogniser(format!("the helper could not be written: {error}")))?;
    let whisper = &voice.whisper;
    let python = whisper
        .command
        .as_ref()
        .map(|command| command.words().iter().map(|word| home(word, dirs.home.as_deref())).collect())
        .unwrap_or_default();
    let setup = Setup {
        python,
        helper,
        model: whisper.model.clone(),
        device: whisper.device.as_str().to_string(),
        compute_type: whisper.compute_type.as_str().to_string(),
    };
    Ok((setup, idle(whisper.unload_after_minutes)))
}

/// `unload_after_minutes` as a time. More minutes than a `Duration` holds
/// is never, as `null` is: someone who wants the model kept may well type
/// a very large number, and it must not wrap to a small one.
fn idle(minutes: Option<u64>) -> Option<Duration> {
    minutes?.checked_mul(60).map(Duration::from_secs)
}

/// `~/` at the start of a word is the home: a command in daemon.json is
/// not read by a shell, and a path to a venv is written the way it is
/// typed.
fn home(word: &str, home: Option<&std::path::Path>) -> String {
    match (word.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest).display().to_string(),
        _ => word.to_string(),
    }
}

/// What one recording is heard with: the language, the prompt and the
/// words to expect. Blank is none.
///
/// The prompt's terms are hotwords as well as the prompt. whisper reads the
/// prompt before the first 30 seconds only — with no conditioning on the
/// previous window, faster-whisper drops it after — while hotwords come
/// before every window: without them a voice note longer than half a
/// minute heard "worktree" as "Work3" from then on (measured on opolelink,
/// 2026-10-19).
fn hints(voice: &Voice) -> Hints {
    let prompt = voice.whisper.prompt.trim();
    let mut hotwords: Vec<String> = Vec::new();
    let terms = prompt.split([',', ';', '\n']).map(|term| term.trim().trim_end_matches(['.', '!', '?', '…']).trim());
    for word in terms.chain(voice.vocabulary.iter().map(|word| word.trim())) {
        if !word.is_empty() && !hotwords.iter().any(|known| known.to_lowercase() == word.to_lowercase()) {
            hotwords.push(word.to_string());
        }
    }
    Hints {
        language: voice.whisper.language.as_deref().and_then(language),
        prompt: Some(prompt.to_string()).filter(|prompt| !prompt.is_empty()),
        hotwords,
    }
}

/// The language as whisper names it: `ru` of `ru-RU` — Gemini's
/// `languages` take tags, and a person who wrote one there writes it here
/// too, where faster-whisper refuses every recording for it. Blank and
/// `auto` detect.
fn language(written: &str) -> Option<String> {
    let primary = written.trim().split(['-', '_']).next().unwrap_or_default().to_lowercase();
    (!primary.is_empty() && primary != "auto").then_some(primary)
}

/// After a change of daemon.json that [`whisper_outdated`] saw: the worker
/// stays only if it is the one `now` describes. Compared against the worker
/// there is when the lock is had, not the one there was at the change: a
/// recording with the new settings may have started its own meanwhile.
pub(crate) fn whisper_settle(warm: &Warm, dirs: &Dirs, now: &Voice) {
    let listens = now.enabled && now.provider == VoiceProvider::Whisper;
    let wanted = if listens { whisper_setup(dirs, now).ok().map(|(setup, _)| setup) } else { None };
    warm.keep_only(wanted.as_ref());
}

/// Whether the worker of `was` has no place in `now`: whisper is no longer
/// what listens, or listens with another model, Python or place. Its
/// memory is freed at once rather than when it would have gone idle; the
/// language, the prompt and the vocabulary are a recording's and need no
/// new one.
pub(crate) fn whisper_outdated(was: &Voice, now: &Voice) -> bool {
    let listens = |voice: &Voice| voice.enabled && voice.provider == VoiceProvider::Whisper;
    let setup = |voice: &Voice| {
        let w = &voice.whisper;
        (w.command.clone(), w.model.clone(), w.device, w.compute_type)
    };
    listens(was) && (!listens(now) || setup(was) != setup(now))
}

/// What the speech request could not do, as the protocol says it (V6). The
/// microphone's failures never reach here: the microphone is the window's.
fn voice_error(error: molf_voice::Error) -> CallError {
    use molf_voice::Error;
    match error {
        Error::NoApiKey => CallError::voice(VoiceFailure::NoApiKey),
        Error::TooLong => CallError::voice(VoiceFailure::TooLong),
        Error::Transport(message) => CallError::voice(VoiceFailure::Transport { message }),
        Error::Service { status, message } => CallError::voice(VoiceFailure::Refused { status, message }),
        Error::NoPython { command, message } => CallError::voice(VoiceFailure::NoPython { command, message }),
        Error::NoWhisper { command, message } => CallError::voice(VoiceFailure::NoWhisper { command, message }),
        Error::NoModel { model, message } => CallError::voice(VoiceFailure::NoModel { model, message }),
        Error::Recogniser(message) => CallError::voice(VoiceFailure::Recogniser { message }),
        Error::MicrophoneOpen(message) | Error::MicrophoneLost(message) | Error::Convert(message) => {
            CallError::failed(message)
        }
        Error::NoMicrophone | Error::Silence => CallError::failed("the microphone is the window's"),
    }
}

/// `audio` into text by the provider `voice` names. Blocking: seconds at a
/// service, or a turn at the warm worker.
pub(crate) fn hear(hub: &Hub, voice: &Voice, audio: &[u8]) -> Result<String, molf_voice::Error> {
    let started = std::time::Instant::now();
    let heard = match voice.provider {
        VoiceProvider::Gemini => transcription(voice).and_then(|request| request.transcribe(audio)),
        VoiceProvider::Whisper => whisper_setup(&hub.dirs, voice).and_then(|(setup, idle)| {
            let heard = hub.whisper().transcribe(&setup, idle, &hints(voice), audio)?;
            tracing::debug!(language = ?heard.language, audio_seconds = heard.audio_seconds, "whisper heard");
            Ok(heard.text)
        }),
    };
    tracing::info!(
        provider = ?voice.provider,
        audio_bytes = audio.len(),
        elapsed = ?started.elapsed(),
        ok = heard.is_ok(),
        "transcribed"
    );
    heard
}

impl Connection {
    /// `None` when the thread took the work: the reply is its.
    pub(super) fn transcribe(&self, id: u32, audio: Vec<u8>) -> Option<CallResult> {
        // Refused here rather than by the service: a request this big is a
        // mistake, and the service's answer to it would be slower and less
        // clear.
        if audio.len() > molf_voice::MAX_AUDIO_BYTES {
            return Some(CallResult::Error(CallError::voice(VoiceFailure::TooLong)));
        }
        // Seconds at the service: on a thread, not on this connection's,
        // which has keystrokes to carry meanwhile. The settings are read
        // now, so a key added to daemon.json since the last request counts.
        let voice = self.hub.config().voice;
        // Off in daemon.json (V8): a client that heard so never asks; one
        // that did not is told, not served.
        if !voice.enabled {
            return Some(CallResult::Error(CallError::voice(VoiceFailure::Disabled)));
        }
        let (hub, outbox) = (self.hub.clone(), self.outbox.clone());
        let spawned = std::thread::Builder::new().name("transcribe".into()).spawn(move || {
            // The helper's answers are another program's words: a shape not
            // foreseen ends this recording, not the daemon (D343).
            let result = contain("transcribe", || match hear(&hub, &voice, &audio) {
                Ok(text) => CallResult::Text { text },
                Err(error) => CallResult::Error(voice_error(error)),
            })
            .unwrap_or_else(|| CallResult::Error(CallError::failed("the daemon failed at this recording")));
            outbox.reply(id, result);
        });
        match spawned {
            Ok(_) => None,
            Err(error) => Some(CallResult::Error(CallError::failed(format!("no thread for the request: {error}")))),
        }
    }

    /// `None` when the thread took the work: the reply is its.
    pub(super) fn prepare_transcribe(&self, id: u32) -> Option<CallResult> {
        let voice = self.hub.config().voice;
        if !voice.enabled {
            return Some(CallResult::Error(CallError::voice(VoiceFailure::Disabled)));
        }
        if voice.provider == VoiceProvider::Gemini {
            // Nothing to load: what can be known before the recording is
            // whether there is a key.
            return Some(match molf_voice::gemini::api_key(voice.gemini.api_key.as_deref()) {
                Ok(_) => CallResult::TranscribeReady { model: voice.gemini.model, device: None, compute_type: None },
                Err(error) => CallResult::Error(voice_error(error)),
            });
        }
        let (hub, outbox) = (self.hub.clone(), self.outbox.clone());
        let spawned = std::thread::Builder::new().name("transcribe".into()).spawn(move || {
            let result = contain("prepare transcribe", || match prepare(&hub, &voice) {
                Ok(result) => result,
                Err(error) => CallResult::Error(voice_error(error)),
            })
            .unwrap_or_else(|| CallResult::Error(CallError::failed("the daemon failed at loading the recogniser")));
            outbox.reply(id, result);
        });
        match spawned {
            Ok(_) => None,
            Err(error) => Some(CallResult::Error(CallError::failed(format!("no thread for the request: {error}")))),
        }
    }
}

fn prepare(hub: &Arc<Hub>, voice: &Voice) -> Result<CallResult, molf_voice::Error> {
    let (setup, idle) = whisper_setup(&hub.dirs, voice)?;
    let ready = hub.whisper().prepare(&setup, idle)?;
    Ok(CallResult::TranscribeReady {
        model: ready.model,
        device: Some(ready.device),
        compute_type: Some(ready.compute_type),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_tilde_is_the_home_only_at_the_start() {
        let home = PathBuf::from("/home/me");
        assert_eq!(home_of("~/venv/bin/python", Some(&home)), "/home/me/venv/bin/python");
        assert_eq!(home_of("~/venv/bin/python", None), "~/venv/bin/python", "no home: as written");
        assert_eq!(home_of("python3", Some(&home)), "python3");
        assert_eq!(home_of("--with=~/x", Some(&home)), "--with=~/x");
    }

    fn home_of(word: &str, home: Option<&PathBuf>) -> String {
        super::home(word, home.map(PathBuf::as_path))
    }

    /// The section as daemon.json's defaults have it.
    fn voice() -> Voice {
        let defaults =
            molf_settings::document::defaults::<molf_settings::DaemonSettings>(molf_platform::Platform::Linux);
        serde_json::from_value::<molf_settings::DaemonSettings>(defaults).unwrap().voice
    }

    #[test]
    fn the_hints_are_the_language_the_prompt_and_the_vocabulary() {
        let mut voice = voice();
        assert_eq!(hints(&voice).language, None, "detected unless said");
        assert!(hints(&voice).prompt.unwrap().contains("Claude"));
        voice.whisper.language = Some(" ".into());
        voice.whisper.prompt = String::new();
        voice.vocabulary = vec!["flof".into(), " ".into(), "opolelink".into()];
        assert_eq!(
            hints(&voice),
            Hints { language: None, prompt: None, hotwords: vec!["flof".into(), "opolelink".into()] }
        );
    }

    #[test]
    fn the_prompts_terms_are_hotwords_too_for_every_window() {
        let mut voice = voice();
        let defaults = hints(&voice);
        assert!(defaults.hotwords.contains(&"worktree".to_string()), "{:?}", defaults.hotwords);
        assert!(defaults.hotwords.contains(&"flof".to_string()), "the last term, without its full stop");
        voice.whisper.prompt = "Claude Code, worktree; deploy.\nflof!".into();
        voice.vocabulary = vec!["opolelink".into(), "Worktree".into(), "claude code".into()];
        assert_eq!(
            hints(&voice).hotwords,
            ["Claude Code", "worktree", "deploy", "flof", "opolelink"],
            "in order, each once whatever its case"
        );
        assert_eq!(hints(&voice).prompt.as_deref(), Some("Claude Code, worktree; deploy.\nflof!"), "as written");
    }

    #[test]
    fn a_language_tag_is_whispers_name_for_it() {
        for (written, named) in
            [("ru", Some("ru")), ("ru-RU", Some("ru")), (" EN_us ", Some("en")), ("yue", Some("yue"))]
        {
            assert_eq!(language(written).as_deref(), named, "{written}");
        }
        for detect in ["", " ", "auto", "Auto", "-RU"] {
            assert_eq!(language(detect), None, "{detect:?}");
        }
    }

    #[test]
    fn minutes_too_many_to_count_are_never() {
        assert_eq!(idle(None), None);
        assert_eq!(idle(Some(0)), Some(Duration::ZERO));
        assert_eq!(idle(Some(15)), Some(Duration::from_secs(900)));
        assert_eq!(idle(Some(u64::MAX / 60 + 1)), None, "would wrap to a small number");
        assert_eq!(idle(Some(9_999_999_999_999_999_999)), None);
        // Large but countable: the worker's arithmetic takes it (whisper.rs).
        assert_eq!(idle(Some(200_000_000_000_000_000)), Some(Duration::from_secs(12_000_000_000_000_000_000)));
    }

    #[test]
    fn the_worker_goes_when_whisper_no_longer_listens_or_listens_otherwise() {
        let mut was = voice();
        was.enabled = true;
        assert!(!whisper_outdated(&was, &was), "gemini: there is no worker");
        was.provider = VoiceProvider::Whisper;
        let mut now = was.clone();
        now.whisper.prompt = "other words".into();
        now.whisper.language = Some("ru".into());
        assert!(!whisper_outdated(&was, &now), "a recording's hints need no new worker");
        now.whisper.model = "small".into();
        assert!(whisper_outdated(&was, &now));
        let mut off = was.clone();
        off.enabled = false;
        assert!(whisper_outdated(&was, &off));
        let mut gemini = was.clone();
        gemini.provider = VoiceProvider::Gemini;
        assert!(whisper_outdated(&was, &gemini));
    }
}
