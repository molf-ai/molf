//! How much of an account's limits is used: one request with the account's
//! own token, and its answer read into the protocol's terms (D295).
//!
//! The endpoint is the one Claude Code's `/usage` asks, with its headers.
//! Undocumented, so the reading is lenient: a window that is missing is
//! `None`, a number may be a float, and `used_percentage` stands in for
//! `utilization` should the name change.

use std::time::Duration;

use molf_proto::{Limit, ScopedLimit, UsageProblem, UsageReport};
use serde_json::Value;

pub const URL: &str = "https://api.anthropic.com/api/oauth/usage";

/// Points the asks at a stand-in service: a test's, or a demo's that
/// serves made-up numbers (D340). Not a setting of the person's.
pub const URL_VARIABLE: &str = "MOLF_USAGE_URL";

static CHOSEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Takes `MOLF_USAGE_URL` from the environment the daemon was started
/// with, before the login shell's replaces it (D208) — which does not
/// carry it.
pub fn choose() {
    chosen();
}

/// Where the usage is asked, as `choose` found it; in a daemon that never
/// took the login shell's environment (a test's, in its own process), as
/// the environment says now.
pub fn chosen() -> String {
    CHOSEN.get_or_init(|| url(std::env::var(URL_VARIABLE).ok().as_deref())).clone()
}

/// Where the usage is asked: `URL`, or what `MOLF_USAGE_URL` names when
/// it is plain HTTP to this machine.
pub fn url(variable: Option<&str>) -> String {
    local_url(URL_VARIABLE, URL, variable)
}

/// `default`, or `value` — what the variable `name` says — when it is plain
/// HTTP to this machine. Anywhere else, the variable is ignored: whoever can
/// set the daemon's environment can read the tokens anyway, but a stray
/// variable must not be what sends one off the host. Codex's stand-in
/// (`MOLF_CODEX_USAGE_URL`, D370) is held to the same.
pub fn local_url(name: &str, default: &str, value: Option<&str>) -> String {
    let Some(asked) = value.filter(|v| !v.is_empty()) else { return default.to_string() };
    let host = asked
        .strip_prefix("http://")
        .map(|rest| rest.split(['/', '?', '#']).next().unwrap_or_default())
        // A user before an `@` would make the host what follows it.
        .filter(|authority| !authority.contains('@'))
        .map(|authority| match authority.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or_default(),
            None => authority.split(':').next().unwrap_or_default(),
        });
    match host {
        Some("127.0.0.1" | "localhost" | "::1") => {
            tracing::info!(url = asked, variable = name, "usage asked of a stand-in service");
            asked.to_string()
        }
        _ => {
            tracing::warn!(url = asked, "{name} is not plain HTTP to this machine: ignored");
            default.to_string()
        }
    }
}

/// The whole request, connection included. A host on a slow link still
/// answers in a second or two; past this something is wrong.
const TIMEOUT: Duration = Duration::from_secs(15);

/// The client both usage requests are made with.
pub(super) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        // A refusal is an answer with a status, not an error to lose it in.
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        .build()
        .new_agent()
}

/// What came back: the body of a 2xx, else the status as a refusal. An
/// error says what the transport said, which never quotes a request
/// header — the token's place.
pub(super) fn answer(reply: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<String, UsageProblem> {
    let mut reply = reply.map_err(|error| UsageProblem::Unreachable { detail: error.to_string() })?;
    let status = reply.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(UsageProblem::Refused { status });
    }
    reply.body_mut().read_to_string().map_err(|error| UsageProblem::Unreachable { detail: error.to_string() })
}

/// Asks `url` with `token`, blocking: for the poller's own thread. The
/// token goes into the header and nowhere else.
pub fn fetch(url: &str, token: &str, now: u64) -> Result<UsageReport, UsageProblem> {
    let reply = agent()
        .get(url)
        .header("Authorization", &format!("Bearer {token}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", "claude-code/2.1.0")
        .header("Accept", "application/json")
        .call();
    parse(&answer(reply)?, now)
}

/// The answer's body; `now` is when it came.
pub fn parse(body: &str, now: u64) -> Result<UsageReport, UsageProblem> {
    let value: Value = serde_json::from_str(body)
        .map_err(|error| UsageProblem::Unreachable { detail: format!("not JSON: {error}") })?;
    if !value.is_object() {
        return Err(UsageProblem::Unreachable { detail: "not an object".into() });
    }
    let scoped = value
        .get("limits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|limit| limit.get("kind").and_then(Value::as_str) == Some("weekly_scoped"))
        .filter_map(|limit| {
            let model = limit.pointer("/scope/model")?;
            let name = ["display_name", "name", "id"].iter().find_map(|key| model.get(*key)?.as_str())?;
            Some(ScopedLimit { name: name.to_string(), limit: window(limit)? })
        })
        .collect();
    Ok(UsageReport {
        at: now,
        five_hour: value.get("five_hour").and_then(window),
        seven_day: value.get("seven_day").and_then(window),
        scoped,
    })
}

/// One window: its percentage and when it starts over. A window with no
/// number is no window.
fn window(value: &Value) -> Option<Limit> {
    let percent = ["utilization", "used_percentage", "percent"].iter().find_map(|key| value.get(*key)?.as_f64())?;
    let resets_at = value.get("resets_at").and_then(|at| match at {
        Value::String(text) => chrono::DateTime::parse_from_rfc3339(text).ok().map(|at| at.timestamp()),
        Value::Number(number) => number.as_i64(),
        _ => None,
    });
    Some(Limit { percent: percent as f32, resets_at: resets_at.and_then(|at| u64::try_from(at).ok()) })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    use super::*;

    /// An answer of the shape the service gives, with what the request
    /// names: both windows, a model's own week, and windows not asked for.
    const ANSWER: &str = r#"{
        "five_hour": {"utilization": 37.5, "resets_at": "2026-10-18T15:00:00.123456+00:00"},
        "seven_day": {"utilization": 81, "resets_at": "2026-10-21T09:00:00Z"},
        "seven_day_oauth_apps": null,
        "seven_day_opus": {"utilization": 0, "resets_at": null},
        "limits": [
            {"kind": "weekly_scoped", "percent": 12, "resets_at": "2026-10-22T00:00:00+00:00",
             "scope": {"model": {"display_name": "Fable", "id": "fable"}}},
            {"kind": "something_new", "percent": 99}
        ]
    }"#;

    #[test]
    fn both_windows_and_a_models_week_are_read() {
        let report = parse(ANSWER, 7).unwrap();
        assert_eq!(report.at, 7);
        assert_eq!(report.five_hour, Some(Limit { percent: 37.5, resets_at: Some(1_792_335_600) }));
        assert_eq!(report.seven_day, Some(Limit { percent: 81.0, resets_at: Some(1_792_573_200) }));
        assert_eq!(
            report.scoped,
            [ScopedLimit { name: "Fable".into(), limit: Limit { percent: 12.0, resets_at: Some(1_792_627_200) } }]
        );
    }

    #[test]
    fn what_is_missing_is_none_and_another_name_for_the_number_is_read() {
        let report = parse(r#"{"five_hour": {"used_percentage": 3.25}, "seven_day": null}"#, 0).unwrap();
        assert_eq!(report.five_hour, Some(Limit { percent: 3.25, resets_at: None }));
        assert_eq!((report.seven_day, report.scoped.len()), (None, 0));
        assert!(matches!(parse("<html>", 0), Err(UsageProblem::Unreachable { .. })));
        assert!(matches!(parse("[]", 0), Err(UsageProblem::Unreachable { .. })));
    }

    /// One answer from a listener on this machine, and the request it got.
    pub(crate) fn serve_once(status: &str, body: &'static str) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/oauth/usage", listener.local_addr().unwrap());
        let status = status.to_string();
        let served = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = Vec::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim_end().is_empty() {
                    break;
                }
                head.push(line.trim_end().to_string());
            }
            let mut stream = stream;
            write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                .unwrap();
            head
        });
        (url, served)
    }

    /// The request as Claude Code makes it, against a listener here: the
    /// real service is never asked by a test.
    #[test]
    fn the_request_carries_the_token_and_the_beta_header() {
        let (url, served) = serve_once("200 OK", ANSWER);
        let report = fetch(&url, "sk-test-not-a-token", 9).unwrap();
        assert_eq!(report.five_hour.map(|l| l.percent), Some(37.5));
        let head: Vec<String> = served.join().unwrap().into_iter().map(|line| line.to_ascii_lowercase()).collect();
        assert!(head[0].starts_with("get /api/oauth/usage "), "{head:?}");
        for wanted in ["authorization: bearer sk-test-not-a-token", "anthropic-beta: oauth-2025-04-20"] {
            assert!(head.iter().any(|line| line == wanted), "{wanted} in {head:?}");
        }
        assert!(head.iter().any(|line| line.starts_with("user-agent: claude-code/")), "{head:?}");
    }

    #[test]
    fn a_stand_in_service_is_taken_only_on_this_machine() {
        assert_eq!(url(None), URL);
        assert_eq!(url(Some("")), URL);
        for here in ["http://127.0.0.1:4100/api/oauth/usage", "http://localhost:9/u", "http://[::1]:80/x"] {
            assert_eq!(url(Some(here)), here);
        }
        for away in [
            "https://127.0.0.1/usage",
            "http://example.com/usage",
            "http://127.0.0.1.example.com/usage",
            "http://localhost@example.com/usage",
            "http://localhost:80@example.com/usage",
            "127.0.0.1:4100",
        ] {
            assert_eq!(url(Some(away)), URL, "{away}");
        }
    }

    #[test]
    fn a_refusal_is_its_status_and_nothing_quotes_the_token() {
        let (url, served) = serve_once("429 Too Many Requests", "{}");
        assert_eq!(fetch(&url, "sk-test-secret", 0), Err(UsageProblem::Refused { status: 429 }));
        served.join().unwrap();
        // Nobody listening: the transport's words, without the token.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        match fetch(&format!("http://{closed}/"), "sk-test-secret", 0) {
            Err(UsageProblem::Unreachable { detail }) => assert!(!detail.contains("sk-test-secret"), "{detail}"),
            other => panic!("{other:?}"),
        }
    }
}
