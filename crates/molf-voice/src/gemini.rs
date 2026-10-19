//! One request to Gemini's transcription model (D100).
//!
//! The Interactions API, `POST /v1beta/interactions`, with the audio inline
//! as base64: the Files API would be a second round trip for a recording
//! that is never longer than one request carries. The reply's text is in
//! `steps[].content[].text`; the `output_text` of the SDKs is not on the
//! wire. Both were checked against the live service — `research/voice`.

use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};

use crate::{API_KEY_VARIABLE, Error};

const URL: &str = "https://generativelanguage.googleapis.com/v1beta/interactions";

/// A recording is a minute of speech; the service answers in seconds. Longer
/// than this and something is wrong, and the person is better told than kept
/// waiting.
const TIMEOUT: Duration = Duration::from_secs(90);

/// `Smart` drops fillers and self-corrections and formats numbers; `Verbatim`
/// keeps every word as said. Its own type rather than the settings' one: the
/// daemon translates `voice.mode`, and this crate stays out of the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Smart,
    Verbatim,
}

/// The key a request carries: the configured one, else the daemon's
/// environment; blank counts as unset in both.
pub fn api_key(configured: Option<&str>) -> Result<String, Error> {
    configured
        .map(str::to_string)
        .filter(|key| !key.trim().is_empty())
        .or_else(|| std::env::var(API_KEY_VARIABLE).ok().filter(|key| !key.trim().is_empty()))
        .ok_or(Error::NoApiKey)
}

/// Everything one request needs, built from the daemon's settings when
/// `Transcribe` arrives (D101). The window never sees the key, so a missing
/// one is only found out after the recording — the price of keeping the
/// secret in one place (V7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub api_key: String,
    pub model: String,
    pub mode: Mode,
    pub languages: Vec<String>,
    pub vocabulary: Vec<String>,
}

impl Request {
    /// The JSON body for `wav`.
    pub fn body(&self, wav: &[u8]) -> String {
        let mut config = serde_json::Map::new();
        config.insert(
            "mode".into(),
            match self.mode {
                Mode::Smart => json!("smart"),
                Mode::Verbatim => json!({ "type": "verbatim" }),
            },
        );
        // Absent rather than empty: an empty list is "no language", which the
        // service may read as anything but "detect".
        if !self.languages.is_empty() {
            config.insert("language_codes".into(), json!(self.languages));
        }
        if !self.vocabulary.is_empty() {
            config.insert("custom_vocabulary".into(), json!(self.vocabulary));
        }
        json!({
            "model": self.model,
            "input": [{
                "type": "audio",
                "data": base64::engine::general_purpose::STANDARD.encode(wav),
                "mime_type": mime_type(wav),
            }],
            "generation_config": { "transcription_config": config },
        })
        .to_string()
    }

    /// Send `wav` and wait for the text. Blocking, for a thread of its own.
    pub fn transcribe(&self, wav: &[u8]) -> Result<String, Error> {
        let agent = ureq::Agent::config_builder()
            // A refusal has a message in its body; read it rather than lose
            // it in an error type.
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            .build()
            .new_agent();
        let mut reply = agent
            .post(URL)
            .header("x-goog-api-key", &self.api_key)
            .header("Content-Type", "application/json")
            .send(self.body(wav).as_bytes())
            .map_err(|error| Error::Transport(error.to_string()))?;
        let status = reply.status().as_u16();
        let text = reply.body_mut().read_to_string().map_err(|error| Error::Transport(error.to_string()))?;
        parse_reply(status, &text)
    }
}

/// What the recording is, by its first bytes. The window's is always WAV;
/// a file handed to `ctl transcribe` (D388) may be a voice note in another
/// container, and the service is told which rather than left to guess.
/// Unknown is called WAV: the service then says what it thinks.
fn mime_type(audio: &[u8]) -> &'static str {
    let at = |start: usize, magic: &[u8]| audio.get(start..start + magic.len()) == Some(magic);
    if at(0, b"OggS") {
        "audio/ogg"
    } else if at(0, b"fLaC") {
        "audio/flac"
    } else if at(0, b"FORM") && (at(8, b"AIFF") || at(8, b"AIFC")) {
        "audio/aiff"
    } else if at(0, b"ID3") || (audio.len() > 1 && audio[0] == 0xff && audio[1] & 0xe0 == 0xe0) {
        "audio/mp3"
    } else {
        "audio/wav"
    }
}

/// The text out of a reply, or the service's own words for what it refused.
pub fn parse_reply(status: u16, body: &str) -> Result<String, Error> {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        // Two shapes were seen: `{"error": {...}}`, and the same inside a
        // one-element array. Both carry `message`.
        let message = value
            .pointer("/error/message")
            .or_else(|| value.pointer("/0/error/message"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| body.chars().take(200).collect());
        return Err(Error::Service { status, message });
    }
    let mut text = String::new();
    for step in value.get("steps").and_then(Value::as_array).into_iter().flatten() {
        if step.get("type").and_then(Value::as_str) != Some("model_output") {
            continue;
        }
        for content in step.get("content").and_then(Value::as_array).into_iter().flatten() {
            if content.get("type").and_then(Value::as_str) == Some("text")
                && let Some(part) = content.get("text").and_then(Value::as_str)
            {
                text.push_str(part);
            }
        }
    }
    Ok(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(mode: Mode) -> Request {
        Request {
            api_key: "k".into(),
            model: "gemini-3.5-transcribe".into(),
            mode,
            languages: vec![],
            vocabulary: vec![],
        }
    }

    #[test]
    fn the_body_is_the_documented_inline_form() {
        let body: Value = serde_json::from_str(&request(Mode::Smart).body(b"RIFF")).unwrap();
        assert_eq!(body["model"], "gemini-3.5-transcribe");
        assert_eq!(body["input"][0]["type"], "audio");
        assert_eq!(body["input"][0]["mime_type"], "audio/wav");
        assert_eq!(body["input"][0]["data"], "UklGRg==");
        let config = &body["generation_config"]["transcription_config"];
        assert_eq!(config["mode"], "smart");
        assert!(config.get("language_codes").is_none(), "absent, not empty");
        assert!(config.get("custom_vocabulary").is_none());
    }

    #[test]
    fn verbatim_languages_and_vocabulary_go_where_the_service_reads_them() {
        let mut request = request(Mode::Verbatim);
        request.languages = vec!["ru-RU".into(), "en-US".into()];
        request.vocabulary = vec!["molf".into(), "Claude Code".into()];
        let body: Value = serde_json::from_str(&request.body(b"")).unwrap();
        let config = &body["generation_config"]["transcription_config"];
        assert_eq!(config["mode"], json!({ "type": "verbatim" }));
        assert_eq!(config["language_codes"], json!(["ru-RU", "en-US"]));
        assert_eq!(config["custom_vocabulary"], json!(["molf", "Claude Code"]));
    }

    #[test]
    fn a_file_is_sent_as_what_it_is() {
        assert_eq!(mime_type(&crate::wav::wrap(&[0; 4])), "audio/wav");
        assert_eq!(mime_type(b"OggS\0\x02"), "audio/ogg");
        assert_eq!(mime_type(b"fLaC\0"), "audio/flac");
        assert_eq!(mime_type(b"FORM\0\0\0\x10AIFF"), "audio/aiff");
        assert_eq!(mime_type(b"ID3\x04"), "audio/mp3");
        assert_eq!(mime_type(&[0xff, 0xfb, 0x90]), "audio/mp3");
        assert_eq!(mime_type(b""), "audio/wav");
        let body: Value = serde_json::from_str(&request(Mode::Smart).body(b"OggS")).unwrap();
        assert_eq!(body["input"][0]["mime_type"], "audio/ogg");
    }

    /// The reply of 2026-09-23, trimmed to what is read.
    const REPLY: &str = r#"{
      "id": "v1_x", "status": "completed",
      "steps": [{ "content": [{ "text": "The birch canoe slid on the smooth planks. ", "type": "text" }], "type": "model_output" }],
      "object": "interaction", "model": "gemini-3.5-transcribe"
    }"#;

    #[test]
    fn the_text_is_read_from_the_model_output_steps() {
        assert_eq!(parse_reply(200, REPLY).unwrap(), "The birch canoe slid on the smooth planks.");
        let two = r#"{"steps":[{"type":"model_output","content":[{"type":"text","text":"a "},{"type":"text","text":"b"}]},{"type":"other","content":[{"type":"text","text":"no"}]}]}"#;
        assert_eq!(parse_reply(200, two).unwrap(), "a b");
    }

    #[test]
    fn silence_is_an_empty_string_not_an_error() {
        let silent = r#"{"steps":[{"type":"model_output","content":[{"text":"","type":"text"}]}]}"#;
        assert_eq!(parse_reply(200, silent).unwrap(), "");
        assert_eq!(parse_reply(200, r#"{"steps":[]}"#).unwrap(), "");
    }

    #[test]
    fn a_refusal_carries_the_service_message_in_either_shape() {
        let key = r#"[{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT"}}]"#;
        assert_eq!(
            parse_reply(400, key),
            Err(Error::Service { status: 400, message: "API key not valid. Please pass a valid API key.".into() })
        );
        let model = r#"{"error":{"message":"Model 'x' not found.","code":"not_found"}}"#;
        assert_eq!(
            parse_reply(404, model),
            Err(Error::Service { status: 404, message: "Model 'x' not found.".into() })
        );
        assert_eq!(
            parse_reply(502, "<html>bad gateway</html>"),
            Err(Error::Service { status: 502, message: "<html>bad gateway</html>".into() })
        );
    }

    #[test]
    fn the_configured_key_comes_before_the_environment() {
        // The environment of a test binary is shared by its tests; this one
        // reads a name no other test sets.
        let no_key = api_key(None);
        match std::env::var(API_KEY_VARIABLE) {
            Ok(key) => assert_eq!(no_key.clone().unwrap(), key),
            Err(_) => assert_eq!(no_key, Err(Error::NoApiKey)),
        }
        assert_eq!(api_key(Some("from-file")).unwrap(), "from-file");
        assert_eq!(api_key(Some("  ")), no_key, "blank is null");
    }
}
