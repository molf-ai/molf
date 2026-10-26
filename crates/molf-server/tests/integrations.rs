//! Integrations through a daemon of the test's own (D400–D402, D404): a
//! token connected and kept where only the daemon reads it, what every
//! client is told — never the token — publishing text and a repository's
//! diff, a token the service stops taking, and the agents' MCP file that
//! follows it all — paste.dev.su's only, OpenRouter's key being no tool
//! (D459). Both services are stand-ins on this machine (`common/paste.rs`,
//! `common/openrouter.rs`); the tokens are fake.

#![cfg(unix)]

mod common;

use std::{os::unix::fs::PermissionsExt, path::Path, process::Command};

use common::{paste::TOKEN, *};
use molf_proto::*;

fn connect_call(base: &str, token: &str) -> Call {
    Call::ConnectIntegration { id: PASTEDEV.into(), token: Secret::new(token), base_url: Some(base.into()) }
}

fn listed(result: CallResult) -> IntegrationInfo {
    match result {
        CallResult::Integrations { list } => list.into_iter().find(|i| i.id == PASTEDEV).expect("pastedev listed"),
        other => panic!("expected the integrations, got {other:?}"),
    }
}

fn failure(peer: &Peer, call: Call) -> IntegrationFailure {
    peer.error(call).integration_failure().cloned().expect("an integration's failure")
}

fn publish(content: &str, name: Option<&str>) -> Call {
    Call::PublishPaste {
        source: PasteSource::Text { content: content.into() },
        name: name.map(str::to_string),
        kind: None,
    }
}

fn secret_file(daemon: &Daemon) -> std::path::PathBuf {
    daemon.dirs.state.join("integrations").join("pastedev.json")
}

fn mcp_file(daemon: &Daemon) -> std::path::PathBuf {
    molf_agents::mcp::mcp_file(&daemon.dirs.runtime)
}

/// Every subscriber hears the integrations as they change.
fn integrations_told(peer: &Peer) -> Option<Vec<IntegrationInfo>> {
    peer.wait_for(|update| match update {
        Update::StateChanged(StateChange { integrations: Some(list), .. }) => Some(list.clone()),
        _ => None,
    })
}

#[test]
fn a_token_is_checked_kept_privately_and_told_to_nobody() {
    let service = paste::start();
    let daemon = start();
    // A window that speaks JSON: what it gets is what a capture shows.
    let window = connect_as(&daemon, Encoding::Json);
    let CallResult::State(state) = window.call(Call::Subscribe) else { panic!() };
    let before = state.integrations.expect("the state lists the integrations");
    let ids: Vec<&str> = before.iter().map(|info| info.id.as_str()).collect();
    assert_eq!(ids, [PASTEDEV, OPENROUTER]);
    assert!(before.iter().all(|info| !info.connected));
    assert!(!mcp_file(&daemon).exists(), "nothing connected, no server for agents");

    let desk = connect(&daemon);
    let info = listed(desk.call(connect_call(&service.base, TOKEN)));
    assert!(info.connected && !info.unverified);
    assert_eq!(info.account.as_deref(), Some("tester"));
    assert_eq!(info.base_url.as_deref(), Some(service.base.as_str()));

    let told = integrations_told(&window).expect("the window hears of it");
    assert_eq!(told, vec![info.clone(), before[1].clone()], "the whole list, OpenRouter as it was");
    // Nothing a client was sent holds the token.
    let sent = serde_json::to_string(&told).unwrap() + &format!("{:?}", listed(desk.call(Call::ListIntegrations)));
    assert!(!sent.contains(TOKEN));

    let file = secret_file(&daemon);
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(file.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
    assert!(std::fs::read_to_string(&file).unwrap().contains(TOKEN), "the daemon's own file has it");
    assert!(!std::fs::read_to_string(daemon.dirs.daemon_file()).unwrap_or_default().contains(TOKEN));

    // Agents of this host get flof's MCP server from now on (D404).
    let config: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(mcp_file(&daemon)).unwrap()).unwrap();
    assert_eq!(config["mcpServers"]["flof"]["args"][0], "mcp");
    assert!(!config.to_string().contains(TOKEN));

    // The stand-in was asked whom the token is for, with it, and nothing else.
    let heard = service.heard();
    assert_eq!(heard.len(), 1);
    assert_eq!((heard[0].method.as_str(), heard[0].path.as_str()), ("GET", "/api/v1/auth/me"));
    assert_eq!(heard[0].authorization.as_deref(), Some(format!("Bearer {TOKEN}").as_str()));
}

#[test]
fn a_refused_token_or_address_keeps_nothing() {
    let service = paste::start();
    let daemon = start();
    let desk = connect(&daemon);
    let refused = failure(&desk, connect_call(&service.base, "pds_test_wrong"));
    assert!(matches!(refused, IntegrationFailure::Refused { status: 401, .. }), "{refused:?}");
    assert!(!secret_file(&daemon).exists());
    assert!(!listed(desk.call(Call::ListIntegrations)).connected);

    let asked = service.heard().len();
    assert_eq!(failure(&desk, connect_call("http://example.com", TOKEN)), IntegrationFailure::BadBaseUrl);
    assert_eq!(failure(&desk, connect_call(&service.base, "pds test x")), IntegrationFailure::BadToken);
    let unknown = Call::ConnectIntegration { id: "pastebin".into(), token: Secret::new(TOKEN), base_url: None };
    assert_eq!(failure(&desk, unknown), IntegrationFailure::UnknownIntegration);
    assert_eq!(service.heard().len(), asked, "none of those reached the service");
    assert_eq!(failure(&desk, publish("hi", None)), IntegrationFailure::NotConnected);
}

#[test]
fn text_is_published_and_the_page_comes_back() {
    let service = paste::start();
    let daemon = start();
    let desk = connect(&daemon);
    listed(desk.call(connect_call(&service.base, TOKEN)));

    let CallResult::Published { url } = desk.call(publish("# Notes\n", Some("notes.md"))) else { panic!() };
    assert!(url.starts_with(&format!("{}/c/", service.base)), "{url}");
    let html = Call::PublishPaste {
        source: PasteSource::Text { content: "<p>hi</p>".into() },
        name: None,
        kind: Some(PasteKind::Html),
    };
    assert!(matches!(desk.call(html), CallResult::Published { .. }));
    let published = service.published();
    assert_eq!(published[0], serde_json::json!({ "type": "markdown", "name": "notes.md", "body": "# Notes\n" }));
    assert_eq!(published[1]["type"], "html");
    assert!(published[1]["name"].is_null());

    assert_eq!(failure(&desk, publish("  \n", None)), IntegrationFailure::Empty);
    let big = "x".repeat(1_048_577);
    assert_eq!(failure(&desk, publish(&big, None)), IntegrationFailure::TooLarge { limit: 1_048_576 });
}

/// A token the service stopped taking is said to every client, so the
/// settings page can offer to connect again; the next success clears it.
#[test]
fn a_token_the_service_stops_taking_is_said_to_everyone() {
    let service = paste::start();
    let temp = temp_dir("molf-t");
    // What a revoked key looks like from here: kept, and refused.
    let integrations = temp.path().join("state").join("integrations");
    std::fs::create_dir_all(&integrations).unwrap();
    let stored = serde_json::json!({ "token": "pds_test_revoked", "base_url": service.base, "verified": true });
    std::fs::write(integrations.join("pastedev.json"), stored.to_string()).unwrap();
    std::fs::set_permissions(integrations.join("pastedev.json"), std::fs::Permissions::from_mode(0o644)).unwrap();
    let daemon = start_in(temp);
    let window = connect(&daemon);
    let CallResult::State(state) = window.call(Call::Subscribe) else { panic!() };
    assert!(state.integrations.unwrap()[0].connected, "the last daemon's token is this one's");
    assert_eq!(
        std::fs::metadata(secret_file(&daemon)).unwrap().permissions().mode() & 0o777,
        0o600,
        "a file others could read is made private when read"
    );
    assert!(mcp_file(&daemon).exists(), "connected before the daemon started: agents get the server");

    let refused = failure(&window, publish("hi", None));
    assert!(matches!(refused, IntegrationFailure::Refused { status: 401, .. }));
    let told = integrations_told(&window).expect("the problem is told");
    assert!(matches!(told[0].problem, Some(IntegrationFailure::Refused { status: 401, .. })));

    // Connected again with a token it takes: the problem goes with the old one.
    let info = listed(window.call(connect_call(&service.base, TOKEN)));
    assert_eq!(info.problem, None);
    assert!(matches!(window.call(publish("hi", None)), CallResult::Published { .. }));
}

#[test]
fn disconnecting_forgets_the_token_and_the_agents_server() {
    let service = paste::start();
    let daemon = start();
    let desk = connect(&daemon);
    listed(desk.call(connect_call(&service.base, TOKEN)));
    assert!(mcp_file(&daemon).exists());

    // Off in daemon.json: agents get nothing, the token stays.
    let edit = |on: bool| SettingEdit { path: vec!["integrations".into(), "agents".into()], value: Some(on.into()) };
    desk.ok(Call::EditDaemonSettings { edits: vec![edit(false)] });
    assert!(until(|| !mcp_file(&daemon).exists()), "integrations.agents = false takes the server away");
    assert!(secret_file(&daemon).exists());
    desk.ok(Call::EditDaemonSettings { edits: vec![edit(true)] });
    assert!(until(|| mcp_file(&daemon).exists()));

    let info = listed(desk.call(Call::DisconnectIntegration { id: PASTEDEV.into() }));
    assert!(!info.connected);
    assert!(!secret_file(&daemon).exists());
    assert!(!mcp_file(&daemon).exists());
    assert_eq!(failure(&desk, publish("hi", None)), IntegrationFailure::NotConnected);
    // Twice is no mistake.
    assert!(!listed(desk.call(Call::DisconnectIntegration { id: PASTEDEV.into() })).connected);
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git").args(args).current_dir(dir).output().expect("git");
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

/// "Share diff" (D405): the daemon reads the session's repository on its
/// host and publishes the patch — one file's, or every change, new files
/// too.
#[test]
fn a_sessions_diff_is_read_on_the_host_and_published() {
    let service = paste::start();
    let daemon = start();
    let desk = connect(&daemon);
    listed(desk.call(connect_call(&service.base, TOKEN)));
    let temp = temp_dir("molf-git");
    let repo = folder(temp.path(), "repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    for (key, value) in [("user.name", "Test"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
        git(&repo, &["config", key, value]);
    }
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();
    std::fs::write(repo.join("new.txt"), "fresh\n").unwrap();
    let session = desk.spawn_program(&repo, Some(sh()), &[]).id;

    let all = Call::PublishPaste { source: PasteSource::Diff { session, path: None }, name: None, kind: None };
    assert!(matches!(desk.call(all), CallResult::Published { .. }));
    let one = Call::PublishPaste {
        source: PasteSource::Diff { session, path: Some("a.txt".into()) },
        name: None,
        kind: None,
    };
    assert!(matches!(desk.call(one), CallResult::Published { .. }));
    let published = service.published();
    let body = published[0]["body"].as_str().unwrap();
    assert!(body.contains("a/a.txt") && body.contains("+two") && body.contains("+fresh"), "{body}");
    assert_eq!((published[0]["name"].as_str(), published[0]["type"].as_str()), (Some("changes.diff"), Some("code")));
    let body = published[1]["body"].as_str().unwrap();
    assert!(body.contains("+two") && !body.contains("fresh"), "{body}");
    assert_eq!(published[1]["name"], "a.txt.diff");

    // Nothing changed: nothing to publish.
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "second"]);
    let again = Call::PublishPaste { source: PasteSource::Diff { session, path: None }, name: None, kind: None };
    assert_eq!(failure(&desk, again), IntegrationFailure::Empty);
}

fn until(mut done: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + WAIT;
    while std::time::Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

/// `molf-server ctl integrations …` with the daemon's directories: its JSON
/// and its exit code. `input` is its standard input.
fn ctl(daemon: &Daemon, args: &[&str], input: &str) -> (serde_json::Value, i32) {
    use std::io::Write as _;
    let mut child = Command::new(env!("CARGO_BIN_EXE_molf-server"))
        .arg("ctl")
        .args(args)
        .arg("--json")
        .args(daemon.dirs.as_args())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(!text.contains(TOKEN) && !String::from_utf8_lossy(&output.stderr).contains(TOKEN), "{text}");
    (serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}")), output.status.code().unwrap())
}

/// How the owner connects a host from its terminal (D400): the token on
/// standard input, so it is in no command line and no shell's history.
#[test]
fn ctl_connects_with_a_token_from_standard_input_and_publishes() {
    let service = paste::start();
    let daemon = start();
    // A window keeps the daemon: `ctl` only watches, and a daemon with
    // nobody else leaves after its idle second (DM3).
    let _window = connect(&daemon);
    let (listed, code) = ctl(&daemon, &["integrations"], "");
    assert_eq!((code, &listed["integrations"][0]["connected"]), (0, &serde_json::json!(false)), "{listed}");

    let base = service.base.as_str();
    let connect = ["integrations", "connect", "pastedev", "--token-file", "-", "--base-url", base];
    let (refused, code) = ctl(&daemon, &connect, "pds_test_wrong\n");
    assert_eq!((code, refused["error"]["code"].as_str()), (2, Some("integration")));
    let (connected, code) = ctl(&daemon, &connect, &format!("{TOKEN}\n"));
    assert_eq!(code, 0, "{connected}");
    assert_eq!(connected["integrations"][0]["account"], "tester");

    let (published, code) = ctl(&daemon, &["integrations", "publish", "-", "--name", "notes.md"], "# hi\n");
    assert_eq!(code, 0, "{published}");
    assert!(published["url"].as_str().unwrap().starts_with(base));
    assert_eq!(service.published()[0]["type"], "markdown");

    let (gone, code) = ctl(&daemon, &["integrations", "disconnect", "pastedev"], "");
    assert_eq!((code, &gone["integrations"][0]["connected"]), (0, &serde_json::json!(false)));
}

fn openrouter_call(base: &str, key: &str) -> Call {
    Call::ConnectIntegration { id: OPENROUTER.into(), token: Secret::new(key), base_url: Some(base.into()) }
}

fn openrouter_listed(result: CallResult) -> IntegrationInfo {
    match result {
        CallResult::Integrations { list } => list.into_iter().find(|i| i.id == OPENROUTER).expect("openrouter listed"),
        other => panic!("expected the integrations, got {other:?}"),
    }
}

/// D459: OpenRouter is a second integration — its key checked by asking
/// for the key, kept as paste.dev.su's token is, told to nobody — and no
/// tool for the agents: connected alone it gives them no MCP server.
#[test]
fn openrouter_is_kept_like_paste_and_gives_the_agents_no_server() {
    let openrouter = common::openrouter::start();
    let service = paste::start();
    let daemon = start();
    let desk = connect(&daemon);
    let key = common::openrouter::KEY;

    let refused = failure(&desk, openrouter_call(&openrouter.base, "sk-or-v1-wrong"));
    assert!(matches!(refused, IntegrationFailure::Refused { status: 401, .. }), "{refused:?}");
    let file = daemon.dirs.state.join("integrations").join("openrouter.json");
    assert!(!file.exists(), "a refused key is not kept");

    let info = openrouter_listed(desk.call(openrouter_call(&openrouter.base, key)));
    assert!(info.connected && !info.unverified);
    assert_eq!(info.account.as_deref(), Some(common::openrouter::LABEL));
    assert_eq!(info.base_url.as_deref(), Some(openrouter.base.as_str()));
    let heard = openrouter.heard();
    assert_eq!(heard.last().map(|(path, _)| path.as_str()), Some("/api/v1/key"));
    assert_eq!(heard.last().and_then(|(_, auth)| auth.clone()), Some(format!("Bearer {key}")));
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    let told = format!("{:?}", desk.call(Call::ListIntegrations));
    assert!(!told.contains(key), "{told}");
    assert!(!mcp_file(&daemon).exists(), "OpenRouter is no tool: no MCP server for the agents");
    assert!(!listed_paste(&desk).connected, "paste.dev.su untouched");

    // paste.dev.su beside it brings the server; gone again, takes it away.
    listed(desk.call(connect_call(&service.base, TOKEN)));
    assert!(mcp_file(&daemon).exists());
    listed(desk.call(Call::DisconnectIntegration { id: PASTEDEV.into() }));
    assert!(!mcp_file(&daemon).exists(), "OpenRouter still connected, and still no server");
    assert!(openrouter_listed(desk.call(Call::ListIntegrations)).connected);

    let gone = openrouter_listed(desk.call(Call::DisconnectIntegration { id: OPENROUTER.into() }));
    assert!(!gone.connected);
    assert!(!file.exists());
}

fn listed_paste(peer: &Peer) -> IntegrationInfo {
    listed(peer.call(Call::ListIntegrations))
}

/// D459: `ctl` connects OpenRouter as it does paste.dev.su, and says what
/// went wrong in OpenRouter's name.
#[test]
fn ctl_connects_openrouter_and_speaks_of_it_by_name() {
    let openrouter = common::openrouter::start();
    let daemon = start();
    let _window = connect(&daemon);
    let base = openrouter.base.as_str();
    let connect = ["integrations", "connect", "openrouter", "--token-file", "-", "--base-url", base];
    let (refused, code) = ctl(&daemon, &connect, "sk-or-v1-wrong\n");
    assert_eq!((code, refused["error"]["code"].as_str()), (2, Some("integration")));
    let said = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(said.contains("OpenRouter") && !said.contains("paste.dev.su"), "{said}");
    let (connected, code) = ctl(&daemon, &connect, &format!("{}\n", common::openrouter::KEY));
    assert_eq!(code, 0, "{connected}");
    assert_eq!(connected["integrations"][1]["id"], "openrouter");
    assert_eq!(connected["integrations"][1]["account"], common::openrouter::LABEL);
    let text = connected.to_string();
    assert!(!text.contains(common::openrouter::KEY), "{text}");
}
