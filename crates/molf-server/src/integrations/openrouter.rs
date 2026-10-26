//! OpenRouter (D459): whether a key is one it takes. The key's use is
//! Claude Code's — the daemon hands it to a session's environment
//! (`hub/openrouter.rs`) and makes no request with it but this one.
//!
//! `GET /api/v1/key` with the key as a bearer is OpenRouter's own "the key
//! in use": `200` with `{"data": {"label", "limit", "usage", …}}`, `401`
//! for a key it does not know. The label is the person's name for the key,
//! or by default a masked fragment of it. The base is what Claude Code is
//! given as `ANTHROPIC_BASE_URL` too, so one address serves both: the
//! check's path is under it.

use molf_proto::IntegrationFailure;
use serde_json::Value;

use super::{VERIFY_TIMEOUT, Verified, agent, store::Token, user_agent};

/// Where OpenRouter speaks Claude Code's protocol, without `/v1`: what its
/// guide for Claude Code names, and where the key's own check is below.
pub const BASE: &str = "https://openrouter.ai/api";

/// A test never reaches the real service: every one names a listener of
/// its own, and no test holds a real key.
fn not_the_real_service(base: &str) {
    #[cfg(test)]
    assert!(!base.starts_with("https://openrouter.ai"), "a test asked the real OpenRouter");
    let _ = base;
}

/// Whether OpenRouter at `base` takes `token`, and the key's label.
pub fn verify(base: &str, token: &Token) -> Result<Verified, IntegrationFailure> {
    not_the_real_service(base);
    let mut reply = agent(VERIFY_TIMEOUT)
        .get(&format!("{base}/v1/key"))
        .header("Authorization", &format!("Bearer {}", token.expose()))
        .header("Accept", "application/json")
        .header("User-Agent", &user_agent())
        .call()
        .map_err(|error| IntegrationFailure::Unreachable { detail: token.redact(&error.to_string()) })?;
    let status = reply.status().as_u16();
    let body = reply.body_mut().read_to_string().unwrap_or_default();
    match status {
        200..=299 => {
            let value: Value = serde_json::from_str(&body)
                .map_err(|_| IntegrationFailure::Unreadable { detail: "the key's answer is not JSON".into() })?;
            let account = value
                .pointer("/data/label")
                .and_then(Value::as_str)
                .map(|label| token.redact(label.trim()))
                .filter(|label| !label.is_empty());
            Ok(Verified { account, verified: true })
        }
        _ => Err(refused(status, &body, token)),
    }
}

/// A refusal in OpenRouter's terms: `{"error": {"code": 401, "message"}}`,
/// its code a number — the status says it already.
fn refused(status: u16, body: &str, token: &Token) -> IntegrationFailure {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let message = value.pointer("/error/message").and_then(Value::as_str).map(|words| token.redact(words));
    IntegrationFailure::Refused { status, code: None, message }
}
