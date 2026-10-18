//! How much of a Codex account's limits is used (D370): one request with the
//! account's own access token, and its answer read into the protocol's
//! terms.
//!
//! The endpoint is the one Codex's own status asks, `wham/usage` of the
//! ChatGPT backend (codex-cli 0.163's binary names it); undocumented, so
//! this rests on what Orca — which shows these limits to its users — sends
//! and reads: the bearer token, the ChatGPT account's id in
//! `ChatGPT-Account-Id`, `User-Agent: codex-cli`, `OpenAI-Beta: codex-1` and
//! an `originator` — here the CLI's own `codex_cli_rs`, where Orca says
//! `Codex Desktop`: the token is the CLI's. The answer is
//! `{plan_type, rate_limit: {primary_window, secondary_window}}`, each
//! window `{used_percent, limit_window_seconds, reset_at}` (seconds since
//! the epoch). Which window is which is told by its length — five hours,
//! a week — and, for a length neither, by its place: the primary is the
//! short one, the secondary the week, as Orca does.

use molf_proto::{Limit, UsageProblem, UsageReport};
use serde_json::Value;

use super::{Secret, usage};

pub const URL: &str = "https://chatgpt.com/backend-api/wham/usage";

/// Points the asks at a stand-in service, on this machine only
/// (`usage::local_url`): a test's, or a demo's.
pub const URL_VARIABLE: &str = "MOLF_CODEX_USAGE_URL";

/// The rolling short window and the week, in seconds.
const FIVE_HOURS: u64 = 5 * 3600;
const WEEK: u64 = 7 * 86_400;

/// How far a window's length may be off and still be that window: older
/// answers said a minute more or less.
const SLACK: u64 = 60;

static CHOSEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Takes `MOLF_CODEX_USAGE_URL` from the environment the daemon was
/// started with, before the login shell's replaces it (D208).
pub fn choose() {
    chosen();
}

/// Where Codex's usage is asked, as `choose` found it.
pub fn chosen() -> String {
    CHOSEN.get_or_init(|| usage::local_url(URL_VARIABLE, URL, std::env::var(URL_VARIABLE).ok().as_deref())).clone()
}

/// Asks `url` with the account's token, blocking: for the poller's own
/// thread. The token goes into the header and nowhere else.
pub fn fetch(url: &str, secret: &Secret, now: u64) -> Result<UsageReport, UsageProblem> {
    let mut request = usage::agent()
        .get(url)
        .header("Authorization", &format!("Bearer {}", secret.token))
        .header("User-Agent", "codex-cli")
        .header("OpenAI-Beta", "codex-1")
        .header("originator", "codex_cli_rs")
        .header("Accept", "application/json");
    if let Some(account) = &secret.account_id {
        request = request.header("ChatGPT-Account-Id", account);
    }
    parse(&usage::answer(request.call())?, now)
}

/// The answer's body; `now` is when it came.
pub fn parse(body: &str, now: u64) -> Result<UsageReport, UsageProblem> {
    let value: Value = serde_json::from_str(body)
        .map_err(|error| UsageProblem::Unreachable { detail: format!("not JSON: {error}") })?;
    if !value.is_object() {
        return Err(UsageProblem::Unreachable { detail: "not an object".into() });
    }
    let windows = value.get("rate_limit");
    let primary = windows.and_then(|w| w.get("primary_window")).and_then(window);
    let secondary = windows.and_then(|w| w.get("secondary_window")).and_then(window);
    let (mut five_hour, mut seven_day) = (None, None);
    for (length, limit) in primary.iter().chain(secondary.iter()) {
        match length.map(kind) {
            Some(Some(Kind::FiveHours)) if five_hour.is_none() => five_hour = Some(*limit),
            Some(Some(Kind::Week)) if seven_day.is_none() => seven_day = Some(*limit),
            _ => {}
        }
    }
    // A length that is neither: the place says it.
    let unknown = |w: Option<(Option<u64>, Limit)>| w.filter(|(length, _)| length.and_then(kind).is_none());
    if five_hour.is_none()
        && let Some((length, limit)) = unknown(primary)
    {
        tracing::debug!(seconds = ?length, "a Codex window of another length, taken as the short one");
        five_hour = Some(limit);
    }
    if seven_day.is_none()
        && let Some((length, limit)) = unknown(secondary)
    {
        tracing::debug!(seconds = ?length, "a Codex window of another length, taken as the week");
        seven_day = Some(limit);
    }
    Ok(UsageReport { at: now, five_hour, seven_day, scoped: Vec::new() })
}

#[derive(Clone, Copy)]
enum Kind {
    FiveHours,
    Week,
}

fn kind(seconds: u64) -> Option<Kind> {
    if seconds.abs_diff(FIVE_HOURS) <= SLACK {
        Some(Kind::FiveHours)
    } else if seconds.abs_diff(WEEK) <= SLACK {
        Some(Kind::Week)
    } else {
        None
    }
}

/// One window: its length when it says one, its percentage, when it
/// starts over. A window with no number is no window.
fn window(value: &Value) -> Option<(Option<u64>, Limit)> {
    let percent = value.get("used_percent")?.as_f64()?;
    let length = value.get("limit_window_seconds").and_then(Value::as_f64).filter(|s| *s > 0.0).map(|s| s as u64);
    let resets_at = value.get("reset_at").and_then(Value::as_f64).filter(|at| *at > 0.0).map(|at| at as u64);
    Some((length, Limit { percent: percent as f32, resets_at }))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;
    use crate::accounts::usage::tests::serve_once;

    /// An answer of the shape the service gives: the plan, both windows,
    /// and what else it says that is not read.
    const ANSWER: &str = r#"{
        "plan_type": "pro",
        "rate_limit": {
            "allowed": true,
            "primary_window": {"used_percent": 37, "limit_window_seconds": 18000, "reset_after_seconds": 100, "reset_at": 1792335600},
            "secondary_window": {"used_percent": 81.5, "limit_window_seconds": 604800, "reset_at": 1792573200}
        },
        "credits": {"has_credits": false}
    }"#;

    #[test]
    fn both_windows_are_read_by_their_length() {
        let report = parse(ANSWER, 7).unwrap();
        assert_eq!(report.at, 7);
        assert_eq!(report.five_hour, Some(Limit { percent: 37.0, resets_at: Some(1_792_335_600) }));
        assert_eq!(report.seven_day, Some(Limit { percent: 81.5, resets_at: Some(1_792_573_200) }));
        assert!(report.scoped.is_empty());
        // The other way round, a minute off: still by the length.
        let swapped = r#"{"rate_limit": {
            "primary_window": {"used_percent": 5, "limit_window_seconds": 604860},
            "secondary_window": {"used_percent": 9, "limit_window_seconds": 17940}}}"#;
        let report = parse(swapped, 0).unwrap();
        assert_eq!(report.five_hour.map(|l| l.percent), Some(9.0));
        assert_eq!(report.seven_day.map(|l| l.percent), Some(5.0));
    }

    #[test]
    fn a_length_neither_is_placed_by_its_place_and_what_is_missing_is_none() {
        let odd = r#"{"rate_limit": {
            "primary_window": {"used_percent": 12, "limit_window_seconds": 3600},
            "secondary_window": {"used_percent": 34}}}"#;
        let report = parse(odd, 0).unwrap();
        assert_eq!(
            (report.five_hour.map(|l| l.percent), report.seven_day.map(|l| l.percent)),
            (Some(12.0), Some(34.0))
        );
        let bare = parse(r#"{"plan_type": "free", "rate_limit": {"primary_window": null}}"#, 0).unwrap();
        assert_eq!((bare.five_hour, bare.seven_day), (None, None));
        assert_eq!(parse(r#"{"plan_type": "plus"}"#, 0).unwrap().five_hour, None);
        // A week in the primary's place is the week, not the short one.
        let week_only = r#"{"rate_limit": {"primary_window": {"used_percent": 3, "limit_window_seconds": 604800}}}"#;
        let report = parse(week_only, 0).unwrap();
        assert_eq!((report.five_hour, report.seven_day.map(|l| l.percent)), (None, Some(3.0)));
        assert!(matches!(parse("<html>", 0), Err(UsageProblem::Unreachable { .. })));
        assert!(matches!(parse("[]", 0), Err(UsageProblem::Unreachable { .. })));
    }

    /// The request as Orca makes it, against a listener here: the real
    /// service is never asked by a test.
    #[test]
    fn the_request_carries_the_token_and_the_account() {
        let (url, served) = serve_once("200 OK", ANSWER);
        let secret = Secret { token: "eyJ-test-not-a-token".into(), account_id: Some("acc-1".into()) };
        let report = fetch(&url, &secret, 9).unwrap();
        assert_eq!(report.five_hour.map(|l| l.percent), Some(37.0));
        let head: Vec<String> = served.join().unwrap().into_iter().map(|line| line.to_ascii_lowercase()).collect();
        for wanted in [
            "authorization: bearer eyj-test-not-a-token",
            "chatgpt-account-id: acc-1",
            "user-agent: codex-cli",
            "openai-beta: codex-1",
        ] {
            assert!(head.iter().any(|line| line == wanted), "{wanted} in {head:?}");
        }
        assert!(head.iter().any(|line| line.starts_with("originator: ")), "{head:?}");
    }

    #[test]
    fn a_refusal_is_its_status_and_nothing_quotes_the_token() {
        for (status, code) in [("401 Unauthorized", 401), ("429 Too Many Requests", 429)] {
            let (url, served) = serve_once(status, "{}");
            assert_eq!(fetch(&url, &Secret::bearer("eyJ-secret"), 0), Err(UsageProblem::Refused { status: code }));
            let head = served.join().unwrap();
            assert!(!head.iter().any(|line| line.to_ascii_lowercase().starts_with("chatgpt-account-id")), "{head:?}");
        }
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        match fetch(&format!("http://{closed}/"), &Secret::bearer("eyJ-secret"), 0) {
            Err(UsageProblem::Unreachable { detail }) => assert!(!detail.contains("eyJ-secret"), "{detail}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_stand_in_service_is_taken_only_on_this_machine() {
        let url = |value| usage::local_url(URL_VARIABLE, URL, value);
        assert_eq!(url(None), URL);
        assert_eq!(
            url(Some("http://127.0.0.1:4101/backend-api/wham/usage")),
            "http://127.0.0.1:4101/backend-api/wham/usage"
        );
        for away in ["https://127.0.0.1/u", "http://chatgpt.com.example.com/u", "http://localhost@example.com/u"] {
            assert_eq!(url(Some(away)), URL, "{away}");
        }
    }
}
