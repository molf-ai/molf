//! paste.dev.su (D402): who a token belongs to, and a snippet published
//! with it — over its HTTP API, from the host the token is on.
//!
//! Read out of the service's own sources (`volandevovan/pastedev`, its
//! `main` branch, 2026-10): the CLI's `publish` and its MCP server do not use
//! the `POST /paste` its page shows for `curl` — that one takes the body raw
//! and has no name — but `POST /api/v1/snippets` with JSON `{type, name,
//! body}`, answered `201` with the snippet, `url` among its fields. `GET
//! /api/v1/auth/me` is what `pastedev-cli auth` checks a token with: `200`
//! with the user, `401` for a key it does not know, `403` for an account not
//! approved. Refusals come as `{"error": {"code", "message"}}`. A snippet is
//! at most 1 MiB, and public unless asked otherwise.

use std::time::Duration;

use molf_proto::{IntegrationFailure, PasteKind};
use serde_json::{Value, json};

use super::store::Token;

/// Where the service is unless the person says otherwise. The CLI has no
/// default; the address is the one its page and the owner give.
pub const BASE: &str = "https://paste.dev.su";

/// `MAX_SNIPPET_BYTES` of the service: more is refused here, unsent.
pub const LIMIT: usize = 1_048_576;

/// The longest name the service takes, in bytes.
const NAME_MAX: usize = 255;

/// Whom the token is for: a moment's question.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(15);

/// A megabyte up a slow link.
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(30);

/// What the service said of a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub account: Option<String>,
    /// `false`: an instance without the endpoint to ask — kept, and the
    /// first publish is the first word on it.
    pub verified: bool,
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        // A refusal is an answer with a status and the service's envelope,
        // not an error to lose them in.
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}

fn user_agent() -> String {
    format!("flof/{}", env!("CARGO_PKG_VERSION"))
}

/// A test never reaches the real service: every one names a listener of
/// its own.
fn not_the_real_service(base: &str) {
    #[cfg(test)]
    assert!(!base.starts_with(BASE), "a test asked the real paste.dev.su");
    let _ = base;
}

/// Who `token` belongs to, asked at `base`.
pub fn verify(base: &str, token: &Token) -> Result<Verified, IntegrationFailure> {
    not_the_real_service(base);
    let mut reply = agent(VERIFY_TIMEOUT)
        .get(&format!("{base}/api/v1/auth/me"))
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
                .map_err(|_| IntegrationFailure::Unreadable { detail: "the account is not JSON".into() })?;
            let account = value.get("username").and_then(Value::as_str).map(|name| token.redact(name));
            Ok(Verified { account, verified: true })
        }
        // An instance older than the endpoint, or one behind a proxy that
        // does not pass it: nothing to ask, nothing refused.
        404 | 405 => Ok(Verified { account: None, verified: false }),
        _ => Err(refused(status, &body, token)),
    }
}

/// `body` published as a snippet named `name`: its page's address.
pub fn publish(
    base: &str,
    token: &Token,
    body: &str,
    name: Option<&str>,
    kind: PasteKind,
) -> Result<String, IntegrationFailure> {
    not_the_real_service(base);
    if body.trim().is_empty() {
        return Err(IntegrationFailure::Empty);
    }
    if body.len() > LIMIT {
        return Err(IntegrationFailure::TooLarge { limit: LIMIT as u64 });
    }
    let name = name.map(str::trim).filter(|name| !name.is_empty()).map(|name| shorten(name, NAME_MAX));
    let request = json!({ "type": kind.name(), "name": name, "body": body });
    let mut reply = agent(PUBLISH_TIMEOUT)
        .post(&format!("{base}/api/v1/snippets"))
        .header("Authorization", &format!("Bearer {}", token.expose()))
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("User-Agent", &user_agent())
        .send(request.to_string().as_bytes())
        .map_err(|error| IntegrationFailure::Unreachable { detail: token.redact(&error.to_string()) })?;
    let status = reply.status().as_u16();
    let text = reply.body_mut().read_to_string().unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(refused(status, &text, token));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| IntegrationFailure::Unreadable { detail: "the answer is not JSON".into() })?;
    let url = value.get("url").and_then(Value::as_str).unwrap_or_default();
    // An address a client will open: a page, nothing else.
    let page = (url.starts_with("https://") || url.starts_with("http://"))
        && url.bytes().all(|b| b.is_ascii_graphic())
        && !url.contains(token.expose());
    if !page {
        return Err(IntegrationFailure::Unreadable { detail: "the answer names no page".into() });
    }
    Ok(url.to_string())
}

/// A refusal in the service's terms: its envelope when it sent one.
fn refused(status: u16, body: &str, token: &Token) -> IntegrationFailure {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let word = |key: &str| value.pointer(&format!("/error/{key}")).and_then(Value::as_str).map(|w| token.redact(w));
    IntegrationFailure::Refused { status, code: word("code"), message: word("message") }
}

/// At most `max` bytes of `text`, at a character's edge.
fn shorten(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}
