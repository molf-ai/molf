//! paste.dev.su and OpenRouter's key check against a listener on this
//! machine — the real services are never asked by a test — and the token's
//! file.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread::JoinHandle,
};

use molf_proto::{IntegrationFailure, PasteKind};

use super::{
    Verified, openrouter, pastedev,
    store::{self, Store, Stored, Token, base_url},
};

/// A fake token: no test holds a real one.
const TOKEN: &str = "pds_test_x";

fn token() -> Token {
    Token::parse(TOKEN).unwrap()
}

/// One request as the listener got it.
struct Heard {
    head: Vec<String>,
    body: String,
}

/// One answer from a listener on this machine, and the request it got.
fn serve_once(status: &'static str, answer: String) -> (String, JoinHandle<Heard>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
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
        let length = head
            .iter()
            .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length: ").map(str::to_string))
            .map_or(0, |n| n.parse().unwrap());
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let mut stream = stream;
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        )
        .unwrap();
        Heard { head, body: String::from_utf8(body).unwrap() }
    });
    (base, served)
}

fn snippet(base: &str) -> String {
    serde_json::json!({
        "id": "6f1c", "slug": "abc", "type": "code", "name": "main.rs", "body": "fn main() {}",
        "size_bytes": 12, "views": 0, "owner": {"username": "fleffy"},
        "url": format!("{base}/c/abc"), "raw_url": format!("{base}/c/abc/raw"),
        "visibility": "public", "burn_after_read": false,
        "created_at": "2026-10-19T10:00:00Z", "updated_at": "2026-10-19T10:00:00Z"
    })
    .to_string()
}

#[test]
fn a_publish_is_the_clis_request_and_answers_the_page() {
    let (base, served) = serve_once("201 Created", snippet("https://paste.example"));
    let url = pastedev::publish(&base, &token(), "fn main() {}", Some("main.rs"), PasteKind::Code).unwrap();
    assert_eq!(url, "https://paste.example/c/abc");
    let heard = served.join().unwrap();
    let head: Vec<String> = heard.head.iter().map(|line| line.to_ascii_lowercase()).collect();
    assert!(head[0].starts_with("post /api/v1/snippets "), "{head:?}");
    assert!(head.contains(&format!("authorization: bearer {TOKEN}")), "{head:?}");
    assert!(head.contains(&"content-type: application/json".to_string()), "{head:?}");
    let body: serde_json::Value = serde_json::from_str(&heard.body).unwrap();
    assert_eq!(body, serde_json::json!({"type": "code", "name": "main.rs", "body": "fn main() {}"}));
}

#[test]
fn a_nameless_publish_says_so_and_a_long_name_is_cut_at_a_character() {
    let (base, served) = serve_once("201 Created", snippet("https://p.example"));
    pastedev::publish(&base, &token(), "# hi", None, PasteKind::Markdown).unwrap();
    let body: serde_json::Value = serde_json::from_str(&served.join().unwrap().body).unwrap();
    assert_eq!((body["type"].as_str(), body["name"].is_null()), (Some("markdown"), true));

    let (base, served) = serve_once("201 Created", snippet("https://p.example"));
    let long = "я".repeat(200);
    pastedev::publish(&base, &token(), "x", Some(&long), PasteKind::Code).unwrap();
    let body: serde_json::Value = serde_json::from_str(&served.join().unwrap().body).unwrap();
    assert_eq!(body["name"].as_str().unwrap().len(), 254);
}

#[test]
fn a_refusal_is_the_services_envelope_without_the_token() {
    let answer = format!(r#"{{"error": {{"code": "unauthorized", "message": "invalid api key {TOKEN}"}}}}"#);
    let (base, served) = serve_once("401 Unauthorized", answer);
    let refused = pastedev::publish(&base, &token(), "x", None, PasteKind::Code).unwrap_err();
    served.join().unwrap();
    assert_eq!(
        refused,
        IntegrationFailure::Refused {
            status: 401,
            code: Some("unauthorized".into()),
            message: Some("invalid api key …".into())
        }
    );
    // Not the service's shape at all: the status alone.
    let (base, served) = serve_once("502 Bad Gateway", "<html>nginx</html>".into());
    let refused = pastedev::publish(&base, &token(), "x", None, PasteKind::Code).unwrap_err();
    served.join().unwrap();
    assert_eq!(refused, IntegrationFailure::Refused { status: 502, code: None, message: None });
}

#[test]
fn an_answer_that_names_no_page_is_not_taken_for_one() {
    for url in ["javascript:alert(1)", "", "https://x/ y"] {
        let answer = serde_json::json!({ "url": url }).to_string();
        let (base, served) = serve_once("201 Created", answer);
        let refused = pastedev::publish(&base, &token(), "x", None, PasteKind::Code).unwrap_err();
        served.join().unwrap();
        assert!(matches!(refused, IntegrationFailure::Unreadable { .. }), "{url}: {refused:?}");
    }
}

#[test]
fn too_much_or_nothing_is_refused_before_a_connection_is_made() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let big = "x".repeat(pastedev::LIMIT + 1);
    assert_eq!(
        pastedev::publish(&base, &token(), &big, None, PasteKind::Code),
        Err(IntegrationFailure::TooLarge { limit: pastedev::LIMIT as u64 })
    );
    assert_eq!(pastedev::publish(&base, &token(), " \n", None, PasteKind::Code), Err(IntegrationFailure::Empty));
    assert!(listener.accept().is_err(), "nobody knocked");
}

#[test]
fn nobody_listening_is_unreachable_in_words_without_the_token() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    match pastedev::publish(&format!("http://{closed}"), &token(), "x", None, PasteKind::Code) {
        Err(IntegrationFailure::Unreachable { detail }) => assert!(!detail.contains(TOKEN), "{detail}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_token_is_checked_by_asking_whom_it_is_for() {
    let user = r#"{"id": "1", "username": "fleffy", "role": "user", "status": "approved", "created_at": "x"}"#;
    let (base, served) = serve_once("200 OK", user.into());
    let verified = pastedev::verify(&base, &token()).unwrap();
    assert_eq!(verified, Verified { account: Some("fleffy".into()), verified: true });
    let head: Vec<String> = served.join().unwrap().head.iter().map(|l| l.to_ascii_lowercase()).collect();
    assert!(head[0].starts_with("get /api/v1/auth/me "), "{head:?}");
    assert!(head.contains(&format!("authorization: bearer {TOKEN}")));

    // An instance without the endpoint: kept, unconfirmed.
    let (base, served) = serve_once("404 Not Found", String::new());
    assert_eq!(pastedev::verify(&base, &token()).unwrap(), Verified { account: None, verified: false });
    served.join().unwrap();

    let (base, served) = serve_once("403 Forbidden", r#"{"error":{"code":"forbidden","message":"pending"}}"#.into());
    assert!(matches!(pastedev::verify(&base, &token()), Err(IntegrationFailure::Refused { status: 403, .. })));
    served.join().unwrap();
}

#[test]
fn a_token_is_what_was_pasted_and_nothing_that_could_break_a_header() {
    assert_eq!(Token::parse("  pds_test_x\n").unwrap().expose(), TOKEN);
    for bad in ["", "   ", "pds test", "pds\r\nX-Evil: 1", "pds_\u{7f}", "пароль"] {
        assert_eq!(Token::parse(bad), Err(IntegrationFailure::BadToken), "{bad:?}");
    }
    assert_eq!(format!("{:?}", token()), "Token(…)");
}

#[test]
fn the_service_is_reached_over_https_or_on_this_machine_only() {
    let base = |given: &str| base_url(Some(given), pastedev::BASE);
    assert_eq!(base_url(None, pastedev::BASE).unwrap(), "https://paste.dev.su");
    assert_eq!(base_url(Some("  "), pastedev::BASE).unwrap(), "https://paste.dev.su");
    for good in ["https://example.com", "https://example.com/", "HTTPS://paste.example:8443/sub"] {
        assert!(base(good).is_ok(), "{good}");
    }
    assert_eq!(base("https://example.com/").unwrap(), "https://example.com");
    for here in ["http://127.0.0.1:4100", "http://localhost:9", "http://[::1]:80"] {
        assert!(base(here).is_ok(), "{here}");
    }
    for bad in [
        "http://example.com",
        "http://127.0.0.1.example.com",
        "http://localhost@example.com",
        "https://user:pw@example.com",
        "https://example.com/?q=1",
        "ftp://example.com",
        "example.com",
        "https://",
        "https://exa mple.com",
        "https://example.com:http",
    ] {
        assert_eq!(base(bad), Err(IntegrationFailure::BadBaseUrl), "{bad}");
    }
}

#[test]
fn words_lose_the_token_and_their_tail() {
    assert_eq!(store::redact("key pds_test_x refused pds_test_x", TOKEN), "key … refused …");
    let long = "w".repeat(2000);
    assert_eq!(store::redact(&long, TOKEN).chars().count(), 501);
}

#[cfg(unix)]
#[test]
fn the_token_is_kept_where_only_its_owner_reads_it() {
    use std::os::unix::fs::PermissionsExt;
    let state = tempfile::tempdir().unwrap();
    let store = Store::new(state.path());
    let stored = Stored {
        token: token(),
        base_url: "http://127.0.0.1:1".into(),
        account: Some("fleffy".into()),
        verified: true,
        stored_at: 1,
    };
    store.save("pastedev", &stored).unwrap();
    let file = store.file("pastedev");
    let mode = |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(file.parent().unwrap()), 0o700);
    assert_eq!(store.load("pastedev"), Some(stored.clone()));

    // Opened up by someone: made private again when read.
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(store.load("pastedev"), Some(stored));
    assert_eq!(mode(&file), 0o600);

    store.remove("pastedev").unwrap();
    assert_eq!(store.load("pastedev"), None);
}

#[test]
fn what_a_client_is_told_has_no_token() {
    let state = tempfile::tempdir().unwrap();
    let dirs = molf_platform::Dirs::new(state.path().join("c"), state.path().join("s"), state.path().join("r"));
    let integrations = super::Integrations::new(&dirs);
    assert!(!integrations.has_tools());
    let list = integrations.list();
    let ids: Vec<&str> = list.iter().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, ["pastedev", "openrouter"], "every known one, connected or not");
    assert!(list.iter().all(|info| !info.connected));
    integrations.put(
        "pastedev",
        Stored { token: token(), base_url: "https://p.example".into(), account: None, verified: false, stored_at: 0 },
    );
    let list = integrations.list();
    assert!(list[0].connected && list[0].unverified);
    let json = serde_json::to_string(&list).unwrap();
    assert!(!json.contains(TOKEN), "{json}");
}

/// A kept file edited to send the token in the clear is not used.
#[test]
fn a_kept_token_for_plain_http_elsewhere_is_not_used() {
    let state = tempfile::tempdir().unwrap();
    let dirs = molf_platform::Dirs::new(state.path().join("c"), state.path().join("s"), state.path().join("r"));
    let stored =
        Stored { token: token(), base_url: "http://example.com".into(), account: None, verified: true, stored_at: 0 };
    Store::new(&dirs.state).save("pastedev", &stored).unwrap();
    assert!(!super::Integrations::new(&dirs).has_tools());
    let here = Stored { base_url: "http://127.0.0.1:9".into(), ..stored };
    Store::new(&dirs.state).save("pastedev", &here).unwrap();
    assert!(super::Integrations::new(&dirs).has_tools());
}

/// A fake OpenRouter key: no test holds a real one.
const KEY: &str = "sk-or-v1-test";

fn key() -> Token {
    Token::parse(KEY).unwrap()
}

/// D459: OpenRouter's key is checked by asking for the key itself, its
/// label the account shown; a key it does not know, or an answer that is
/// not its own, keeps nothing.
#[test]
fn an_openrouter_key_is_checked_by_asking_for_the_key() {
    let answer = format!(r#"{{"data": {{"label": "flof on opolelink {KEY}", "limit": null, "usage": 0.25}}}}"#);
    let (base, served) = serve_once("200 OK", answer);
    let verified = openrouter::verify(&base, &key()).unwrap();
    assert_eq!(verified, Verified { account: Some("flof on opolelink …".into()), verified: true });
    let head: Vec<String> = served.join().unwrap().head.iter().map(|l| l.to_ascii_lowercase()).collect();
    assert!(head[0].starts_with("get /v1/key "), "under the base Claude Code is given: {head:?}");
    assert!(head.contains(&format!("authorization: bearer {KEY}")));

    // No label: connected all the same, named by nothing.
    let (base, served) = serve_once("200 OK", r#"{"data": {"usage": 0}}"#.into());
    assert_eq!(openrouter::verify(&base, &key()).unwrap(), Verified { account: None, verified: true });
    served.join().unwrap();

    let refusal = format!(r#"{{"error": {{"code": 401, "message": "No auth credentials found for {KEY}"}}}}"#);
    let (base, served) = serve_once("401 Unauthorized", refusal);
    assert_eq!(
        openrouter::verify(&base, &key()),
        Err(IntegrationFailure::Refused {
            status: 401,
            code: None,
            message: Some("No auth credentials found for …".into())
        })
    );
    served.join().unwrap();

    let (base, served) = serve_once("500 Internal Server Error", "<html>oops</html>".into());
    assert_eq!(
        openrouter::verify(&base, &key()),
        Err(IntegrationFailure::Refused { status: 500, code: None, message: None })
    );
    served.join().unwrap();

    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    match openrouter::verify(&format!("http://{closed}"), &key()) {
        Err(IntegrationFailure::Unreachable { detail }) => assert!(!detail.contains(KEY), "{detail}"),
        other => panic!("{other:?}"),
    }
}

/// D459: each service has its own address unless the person says another,
/// and a kept OpenRouter key is OpenRouter's — not a tool for the agents.
#[test]
fn each_service_has_its_own_address_and_only_paste_has_tools() {
    assert_eq!(base_url(None, super::default_base("openrouter")).unwrap(), "https://openrouter.ai/api");
    assert_eq!(base_url(None, super::default_base("pastedev")).unwrap(), "https://paste.dev.su");
    let state = tempfile::tempdir().unwrap();
    let dirs = molf_platform::Dirs::new(state.path().join("c"), state.path().join("s"), state.path().join("r"));
    let stored = Stored {
        token: key(),
        base_url: "https://openrouter.ai/api".into(),
        account: None,
        verified: true,
        stored_at: 0,
    };
    Store::new(&dirs.state).save("openrouter", &stored).unwrap();
    let integrations = super::Integrations::new(&dirs);
    assert!(!integrations.has_tools(), "OpenRouter alone: no MCP server for the agents");
    let (kept, base) = integrations.credentials("openrouter").expect("the kept key is used");
    assert_eq!((kept.expose(), base.as_str()), (KEY, "https://openrouter.ai/api"));
    let list = integrations.list();
    assert!(list[1].connected && !list[0].connected);
    assert!(!serde_json::to_string(&list).unwrap().contains(KEY));
}
