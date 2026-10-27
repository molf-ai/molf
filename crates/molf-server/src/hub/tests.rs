//! The snapshot against a change of `daemon.json` (D259): what a subscriber
//! holds last is what the file says, whichever comes first.

use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use molf_proto::{CallResult, DaemonState, ServerMessage, Update};
use molf_settings::DaemonSettings;

use super::Hub;
use crate::{accounts::poll::UsageUrls, launch::Launcher, net::Peer, registry::Outbox, tray::Tray};

/// Long enough for a thread to reach a lock somebody holds. Too short makes
/// the tests below pass when they should not, never fail when they should
/// pass.
const REACH: Duration = Duration::from_millis(200);

fn hub(temp: &tempfile::TempDir) -> Arc<Hub> {
    hub_with(molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run")))
}

fn hub_with(dirs: molf_platform::Dirs) -> Arc<Hub> {
    let file = crate::settings::open(&dirs);
    Hub::new(super::Parts {
        dirs: dirs.clone(),
        config: file.config(),
        launcher: Launcher::install(&dirs),
        tray: Tray::new(None),
        leaving: mpsc::channel().0,
        addresses: Box::new(crate::SystemAddresses),
        settings: file.file(),
        agents: Arc::new(Mutex::new(Vec::new())),
        timing: Default::default(),
    })
}

/// A client of `hub`, and what is queued for it.
fn client(hub: &Hub, peer: Option<Peer>) -> (u64, mpsc::Receiver<ServerMessage>) {
    let (sender, receiver) = mpsc::channel();
    let (waker, reader) = molf_platform::wake::pair().unwrap();
    std::mem::forget(reader);
    (hub.add_client(Outbox::new(sender, Arc::new(waker)), peer).unwrap(), receiver)
}

/// The answer and every change after it, folded the way a client does.
fn held(messages: &mpsc::Receiver<ServerMessage>) -> DaemonState {
    let mut state = None;
    for message in messages.try_iter() {
        match message {
            ServerMessage::Reply(reply) => {
                let CallResult::State(answer) = reply.result else { panic!("not a state: {:?}", reply.result) };
                state = Some(answer);
            }
            ServerMessage::Update(Update::StateChanged(change)) => {
                let state = state.as_mut().expect("a change before the snapshot");
                if let Some(voice) = change.voice {
                    state.voice = voice;
                }
                if let Some(rows) = change.extra_keys {
                    state.extra_keys = Some(rows);
                }
            }
            _ => {}
        }
    }
    state.expect("no snapshot")
}

/// `subscribe` waits for the registry while `set_config` holds it and
/// changes the file's values: what it answers must be the new ones, since
/// the change was told before this client counted as a subscriber.
fn subscribe_during_a_change(hub: &Arc<Hub>, client: u64, change: impl FnOnce(&mut DaemonSettings)) {
    let registry = hub.registry.lock().unwrap();
    let subscriber = {
        let hub = hub.clone();
        thread::spawn(move || hub.subscribe(client, 1))
    };
    thread::sleep(REACH);
    // What `set_config` does under the lock: the value is new, and the
    // change goes to the subscribers there are — not yet this one.
    change(&mut hub.config.write().unwrap());
    drop(registry);
    subscriber.join().unwrap();
}

#[test]
fn a_window_that_subscribes_while_voice_is_switched_on_holds_it_on() {
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let (window, messages) = client(&hub, None);
    subscribe_during_a_change(&hub, window, |config| config.voice.enabled = true);
    assert!(held(&messages).voice, "the snapshot read voice before the lock and missed the change");
}

#[test]
fn a_phone_that_subscribes_while_its_rows_change_holds_the_new_rows() {
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let fingerprint = molf_tls::Fingerprint::parse(&"ab".repeat(32)).unwrap();
    let (phone, messages) = client(&hub, Some(Peer::Device(fingerprint)));
    let rows: molf_settings::daemon::Mobile =
        serde_json::from_value(serde_json::json!({ "extra_keys": [["F1"]] })).unwrap();
    subscribe_during_a_change(&hub, phone, move |config| config.mobile = rows);
    let held = held(&messages).extra_keys.expect("a paired phone gets its rows");
    assert_eq!(held.iter().flatten().map(|key| key.key.as_str()).collect::<Vec<_>>(), ["F1"], "stale rows");
}

#[test]
fn a_change_reaches_a_subscriber_and_the_rows_only_a_phone() {
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let fingerprint = molf_tls::Fingerprint::parse(&"cd".repeat(32)).unwrap();
    let (window, to_window) = client(&hub, None);
    let (phone, to_phone) = client(&hub, Some(Peer::Device(fingerprint)));
    hub.subscribe(window, 1);
    hub.subscribe(phone, 1);
    assert_eq!(held(&to_window).extra_keys, None, "a window got the phone's rows");
    let mut config = hub.config();
    config.voice.enabled = true;
    config.mobile = serde_json::from_value(serde_json::json!({ "extra_keys": [["F2"]] })).unwrap();
    hub.set_config(config);
    let changes = |messages: &mpsc::Receiver<ServerMessage>| {
        messages
            .try_iter()
            .filter_map(|m| match m {
                ServerMessage::Update(Update::StateChanged(change)) => Some(change),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let window = changes(&to_window);
    assert_eq!(window.len(), 1);
    assert_eq!((window[0].voice, window[0].extra_keys.is_some()), (Some(true), false));
    let phone = changes(&to_phone);
    assert_eq!(phone.len(), 1);
    assert_eq!((phone[0].voice, phone[0].extra_keys.is_some()), (Some(true), true));
}

// ------------------------------------------------------------------ accounts (D340)

#[test]
fn a_window_or_a_paired_phone_is_a_viewer_and_the_tray_is_not() {
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let fingerprint = molf_tls::Fingerprint::parse(&"ef".repeat(32)).unwrap();
    let (tray, _to_tray) = client(&hub, None);
    let (phone, _to_phone) = client(&hub, Some(Peer::Device(fingerprint)));
    hub.client_watches(tray);
    hub.subscribe(tray, 1);
    assert!(!hub.has_viewers(), "the tray shows no accounts, and the phone has not subscribed yet");
    hub.subscribe(phone, 1);
    assert!(hub.has_viewers(), "a paired phone that holds the state shows the accounts");
    let (window, _to_window) = client(&hub, None);
    hub.remove_client(phone);
    assert!(!hub.has_viewers());
    hub.subscribe(window, 1);
    assert!(hub.has_viewers());
}

/// A made-up token, far from expiry, for the default account of a home in
/// `root`: only the test's own listener ever sees it.
fn home_with_a_token(root: &std::path::Path) -> std::path::PathBuf {
    let home = root.join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(home.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"main@example.com"}}"#).unwrap();
    std::fs::write(
        home.join(".claude/.credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"sk-test-made-up","expiresAt":99999999999999}}"#,
    )
    .unwrap();
    home
}

/// The first request to `listener` within `wait`, answered with `body`:
/// its head, lower-cased, or `None` when none came.
fn answer_one(listener: &std::net::TcpListener, wait: Duration, body: &str) -> Option<Vec<String>> {
    use std::io::{BufRead as _, Write as _};
    let deadline = std::time::Instant::now() + wait;
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    return None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("{error}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
    let mut head = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.trim_end().is_empty() {
            break;
        }
        head.push(line.trim_end().to_ascii_lowercase());
    }
    let mut stream = stream;
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    Some(head)
}

/// A daemon on a server, no window anywhere, the owner's phone in hand:
/// its subscription is what makes the daemon ask the usage, and the
/// answer reaches the phone.
#[test]
fn a_paired_phone_alone_has_the_usage_asked_and_told() {
    const ANSWER: &str = r#"{"five_hour": {"utilization": 93, "resets_at": "2026-10-19T15:00:00Z"},
        "seven_day": {"utilization": 41}}"#;
    let temp = tempfile::tempdir().unwrap();
    let mut dirs =
        molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    dirs.home = Some(home_with_a_token(temp.path()));
    let hub = hub_with(dirs);
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    service.set_nonblocking(true).unwrap();
    let url = format!("http://{}/api/oauth/usage", service.local_addr().unwrap());
    let fingerprint = molf_tls::Fingerprint::parse(&"12".repeat(32)).unwrap();
    let (phone, to_phone) = client(&hub, Some(Peer::Device(fingerprint)));
    hub.start_accounts_asking(UsageUrls { claude: url, codex: nobody_listens() });
    assert_eq!(answer_one(&service, REACH * 3, ANSWER), None, "asked with nobody to show it to");

    hub.subscribe(phone, 1);
    let head = answer_one(&service, Duration::from_secs(10), ANSWER).expect("the phone's arrival did not ask");
    assert!(head.iter().any(|line| line == "authorization: bearer sk-test-made-up"), "{head:?}");

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let told = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match to_phone.recv_timeout(left) {
            Ok(ServerMessage::Update(Update::StateChanged(change))) => {
                if let Some(accounts) = change.accounts
                    && accounts.list.iter().any(|a| a.usage.report.is_some())
                {
                    break accounts;
                }
            }
            Ok(_) => {}
            Err(_) => panic!("the phone was never told the usage"),
        }
    };
    let report = told.list[0].usage.report.as_ref().unwrap();
    assert_eq!(report.five_hour.map(|l| l.percent), Some(93.0));
    assert_eq!(report.seven_day.map(|l| l.percent), Some(41.0));
}

/// A usage service that is never there: a port that was free a moment ago.
fn nobody_listens() -> String {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    format!("http://{closed}/")
}

/// A home with Codex's default, never logged in here, and `.codex-work`
/// with a made-up login far from expiry: only the test's own listener ever
/// sees its token.
fn home_with_codex(root: &std::path::Path) -> std::path::PathBuf {
    let home = root.join("home");
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::create_dir_all(home.join(".codex-work")).unwrap();
    let login = crate::accounts::codex::tests::chatgpt_login("work@example.com", "pro", 99_999_999_999, "s");
    std::fs::write(home.join(".codex-work/auth.json"), login).unwrap();
    molf_platform::system::canonical(home).unwrap()
}

/// The accounts of `provider` the hub holds, once `pick` likes them.
fn shown_until(
    hub: &Hub,
    provider: molf_proto::Provider,
    pick: impl Fn(&molf_proto::Accounts) -> bool,
) -> molf_proto::Accounts {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let shown = hub.accounts().side(provider).shown.lock().unwrap().clone();
        if pick(&shown) {
            return shown;
        }
        assert!(std::time::Instant::now() < deadline, "never so: {shown:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// D370, D371: a Codex account is chosen where Codex's shim reads it, on
/// its own beside Claude Code's, and nothing is moved for it.
#[test]
fn a_codex_choice_is_kept_for_the_shim_and_moves_nothing() {
    use molf_proto::Provider;
    let temp = tempfile::tempdir().unwrap();
    let mut dirs =
        molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let home = home_with_codex(temp.path());
    dirs.home = Some(home.clone());
    let hub = hub_with(dirs.clone());
    hub.start_accounts_asking(UsageUrls { claude: nobody_listens(), codex: nobody_listens() });
    let shown = shown_until(&hub, Provider::Codex, |a| a.list.len() == 2);
    assert_eq!(shown.active.as_path(), home.join(".codex"), "nothing chosen: the default");
    assert_eq!(shown.list[1].email.as_deref(), Some("work@example.com"));
    assert_eq!(shown.list[1].plan.as_deref(), Some("pro"));
    let mirror = || std::fs::read_to_string(molf_agents::account_file(&dirs.runtime, molf_agents::Agent::Codex));

    let work = home.join(".codex-work");
    hub.set_account(Provider::Codex, &work).unwrap();
    assert_eq!(mirror().unwrap(), format!("{}\n", work.display()));
    assert_eq!(std::fs::read_to_string(dirs.state.join("codex-account")).unwrap(), format!("{}\n", work.display()));
    assert!(!dirs.state.join("claude-account").exists(), "Claude Code's choice is its own");
    let shown = hub.accounts().codex.shown.lock().unwrap().clone();
    assert_eq!((shown.active.as_path(), shown.moves.len()), (work.as_path(), 0));

    hub.set_account(Provider::Codex, &home.join(".codex")).unwrap();
    assert_eq!(mirror().unwrap(), "", "the default is no variable at all");
    let error = hub.set_account(Provider::Codex, &home.join(".claude")).unwrap_err();
    assert_eq!(error.code, molf_proto::ErrorCode::Missing);
    // A Codex directory is no Claude Code account either.
    let error = hub.set_account(Provider::Claude, &work).unwrap_err();
    assert_eq!(error.code, molf_proto::ErrorCode::Missing);
}

/// The phone alone again, for Codex: its token and its ChatGPT account go
/// to the stand-in service, and the windows it answers reach the phone.
#[test]
fn a_paired_phone_alone_has_the_codex_usage_asked_and_told() {
    const ANSWER: &str = r#"{"plan_type": "pro", "rate_limit": {
        "primary_window": {"used_percent": 64, "limit_window_seconds": 18000, "reset_at": 1792335600},
        "secondary_window": {"used_percent": 12, "limit_window_seconds": 604800, "reset_at": 1792573200}}}"#;
    let temp = tempfile::tempdir().unwrap();
    let mut dirs =
        molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    dirs.home = Some(home_with_codex(temp.path()));
    let hub = hub_with(dirs);
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    service.set_nonblocking(true).unwrap();
    let url = format!("http://{}/backend-api/wham/usage", service.local_addr().unwrap());
    let fingerprint = molf_tls::Fingerprint::parse(&"34".repeat(32)).unwrap();
    let (phone, to_phone) = client(&hub, Some(Peer::Device(fingerprint)));
    hub.start_accounts_asking(UsageUrls { claude: nobody_listens(), codex: url });
    assert_eq!(answer_one(&service, REACH * 3, ANSWER), None, "asked with nobody to show it to");

    hub.subscribe(phone, 1);
    let head = answer_one(&service, Duration::from_secs(10), ANSWER).expect("the phone's arrival did not ask");
    assert!(head.iter().any(|line| line == "chatgpt-account-id: acc-1"), "{head:?}");
    assert!(head.iter().any(|line| line.starts_with("authorization: bearer ey")), "{head:?}");

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let told = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match to_phone.recv_timeout(left) {
            Ok(ServerMessage::Update(Update::StateChanged(change))) => {
                assert!(change.accounts.as_ref().is_none_or(|a| a.list.is_empty()), "no Claude Code here");
                if let Some(accounts) = change.codex_accounts
                    && accounts.list.iter().any(|a| a.usage.report.is_some())
                {
                    break accounts;
                }
            }
            Ok(_) => {}
            Err(_) => panic!("the phone was never told the usage"),
        }
    };
    assert_eq!(told.list[0].usage.problem, Some(molf_proto::UsageProblem::NoCredentials), "the default, not in");
    let report = told.list[1].usage.report.as_ref().unwrap();
    assert_eq!(report.five_hour.map(|l| (l.percent, l.resets_at)), Some((64.0, Some(1_792_335_600))));
    assert_eq!(report.seven_day.map(|l| l.percent), Some(12.0));
}

/// D343: a transcript whose reading panicked left its chat's lock poisoned
/// on the way out. That chat is read no further, and the tail goes on for
/// every other — not a panic at the next look, which ends the daemon.
#[test]
fn a_chat_whose_reading_panicked_is_read_no_further_and_the_tail_goes_on() {
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let entry = crate::entry::Entry::new(molf_proto::SessionId(5), Default::default());
    {
        let mut registry = hub.registry.lock().unwrap();
        registry.register(entry.clone());
        registry.list(entry.id);
    }
    let transcript = temp.path().join("conversation.jsonl");
    std::fs::write(&transcript, "").unwrap();
    {
        let mut chat = entry.chat.lock().unwrap();
        chat.set_conversation(Some(crate::chat::Conversation { id: "c".into(), transcript }));
        chat.add_viewer(1);
    }
    assert!(hub.chat_tail_once(), "watched");

    let ended = crate::contain::contain("test", || {
        let _reading = entry.chat.lock().unwrap();
        panic!("a line this reader did not foresee");
    });
    assert!(ended.is_none() && entry.chat.is_poisoned());
    assert!(!hub.chat_tail_once(), "nothing readable is watched any more");
    assert!(!entry.chat.is_poisoned());
    assert!(entry.chat.lock().unwrap().read_from().is_none(), "read no further");
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn port_scanning_requires_a_subscribed_window() {
    use std::sync::atomic::Ordering;
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let (window, _to_window) = client(&hub, None);
    hub.arm_ports();
    hub.arm_periodic_ports();
    assert!(!hub.ports_armed.load(Ordering::Acquire));
    assert!(!hub.ports_recheck.load(Ordering::Acquire));
    let (tray, _to_tray) = client(&hub, None);
    hub.client_watches(tray);
    hub.subscribe(tray, 1);
    let fingerprint = molf_tls::Fingerprint::parse(&"ab".repeat(32)).unwrap();
    let (phone, _to_phone) = client(&hub, Some(Peer::Device(fingerprint)));
    hub.subscribe(phone, 1);
    assert!(!hub.ports_recheck.load(Ordering::Acquire), "neither tray nor phone needs port chips");
    hub.subscribe(window, 1);
    assert!(hub.ports_recheck.load(Ordering::Acquire));
    hub.arm_periodic_ports();
    assert!(hub.ports_recheck.load(Ordering::Acquire), "only one periodic timer is armed");
    hub.remove_client(window);
    assert!(!hub.registry.lock().unwrap().has_port_viewers());
}

#[test]
fn automatic_choice_is_published_for_both_providers_and_manual_choice_clears_its_reason() {
    use molf_proto::{Account, Limit, Provider, Usage, UsageReport, WirePath};
    let temp = tempfile::tempdir().unwrap();
    let dirs = molf_platform::Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let hub = hub_with(dirs.clone());
    let (client, messages) = client(&hub, None);
    hub.subscribe(client, 1);
    for provider in Provider::ALL {
        let now = crate::accounts::automatic::now();
        let main = temp.path().join(provider.folder());
        let other = temp.path().join(format!("{}-other", provider.folder()));
        let list = [(main.clone(), 95.0), (other.clone(), 10.0)]
            .map(|(dir, percent)| Account {
                dir: WirePath::new(dir),
                email: None,
                plan: None,
                default: false,
                usage: Usage {
                    problem: None,
                    report: Some(UsageReport {
                        at: now,
                        five_hour: Some(Limit { percent, resets_at: Some(now + 3600) }),
                        seven_day: Some(Limit { percent: 20.0, resets_at: Some(now + 86400) }),
                        scoped: Vec::new(),
                    }),
                },
            })
            .to_vec();
        hub.publish_accounts(provider, list, Some((main.clone(), false)));
        let shown = hub.accounts.side(provider).shown.lock().unwrap().clone();
        assert_eq!(shown.active.as_path(), other);
        assert_eq!(shown.automatic.as_ref().unwrap().from.as_path(), main);
        assert!(shown.moves.is_empty());
        assert_eq!(hub.accounts.side(provider).choice.read(), Some(other.clone()));
        hub.set_account(provider, &other).unwrap();
        assert!(hub.accounts.side(provider).shown.lock().unwrap().automatic.is_none());
    }
    let updates = messages.try_iter().collect::<Vec<_>>();
    for provider in Provider::ALL {
        assert!(updates.iter().any(|m| matches!(m, ServerMessage::Update(Update::StateChanged(change))
            if change.accounts_of(provider).is_some_and(|a| a.automatic.is_some()))));
    }
    let next = hub_with(dirs);
    assert_eq!(next.accounts.claude.automatic.lock().unwrap().history.cooldowns.len(), 1);
    assert_eq!(next.accounts.codex.automatic.lock().unwrap().history.cooldowns.len(), 1);
}

#[test]
fn project_and_default_choices_only_enrol_the_sessions_they_cover() {
    use molf_agents::{Agent, HookEvent, Signal};
    use molf_proto::{Account, Limit, MoveState, Provider, SessionId, Usage, UsageReport, WirePath};
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let main = temp.path().join(".claude");
    let other = temp.path().join(".claude-other");
    let list = [main.clone(), other.clone()]
        .into_iter()
        .map(|dir| Account { dir: dir.into(), email: None, plan: None, default: false, usage: Usage::default() })
        .collect::<Vec<_>>();
    hub.publish_accounts(Provider::Claude, list.clone(), Some((main.clone(), false)));
    for (id, cwd) in [(1, "/work/app"), (2, "/work/app/nested"), (3, "/work/apple")] {
        let entry = crate::entry::Entry::new(
            SessionId(id),
            crate::entry::Meta { cwd: crate::cwd::CwdTrack::new(cwd.into()), ..Default::default() },
        );
        for signal in [
            Signal::Started,
            Signal::Conversation { id: id.to_string(), transcript: main.join("projects/p/c.jsonl") },
            Signal::Working,
        ] {
            entry.meta.lock().unwrap().agent.apply(
                &HookEvent { session: id, incarnation: 0, agent: Agent::Claude, run: format!("{id}-1"), signal },
                false,
            );
        }
        let mut registry = hub.registry.lock().unwrap();
        registry.register(entry.clone());
        registry.list(entry.id);
    }
    let moving = || {
        let shown = hub.accounts.claude.shown.lock().unwrap();
        assert!(shown.moves.iter().all(|m| m.state == MoveState::AfterTurn), "working turns are never interrupted");
        let mut ids: Vec<_> = shown.moves.iter().map(|m| m.session.0).collect();
        ids.sort();
        ids
    };
    hub.set_project_account(Provider::Claude, "/work/app/nested".as_ref(), Some(&main)).unwrap();
    hub.set_project_account(Provider::Claude, "/work/app".as_ref(), Some(&other)).unwrap();
    assert_eq!(moving(), [1]);
    hub.set_account(Provider::Claude, &other).unwrap();
    assert_eq!(moving(), [1, 3], "the default leaves nested and pending project choices alone");
    hub.set_project_account(Provider::Claude, "/work/app".as_ref(), Some(&main)).unwrap();
    assert_eq!(moving(), [3]);
    hub.set_account(Provider::Claude, &main).unwrap();
    assert!(moving().is_empty());
    let now = crate::accounts::automatic::now();
    let list = list
        .into_iter()
        .enumerate()
        .map(|(i, mut account)| {
            account.usage.report = Some(UsageReport {
                at: now,
                five_hour: Some(Limit { percent: if i == 0 { 95.0 } else { 10.0 }, resets_at: Some(now + 3600) }),
                seven_day: Some(Limit { percent: 10.0, resets_at: Some(now + 86400) }),
                scoped: Vec::new(),
            });
            account
        })
        .collect();
    hub.publish_accounts(Provider::Claude, list, Some((main.clone(), false)));
    assert_eq!(moving(), [3], "automatic switches are scoped like manual default choices");
    let shown = hub.accounts.claude.shown.lock().unwrap().clone();
    assert_eq!(shown.active, WirePath::new(&other));
    assert_eq!(shown.folders.project_limits.len(), 2);
    assert!(shown.folders.projects.iter().all(|p| p.account.as_path() == main));
    hub.set_project_account(Provider::Claude, "/work/app".as_ref(), None).unwrap();
    assert_eq!(moving(), [1, 3], "clearing follows the new default, preserving the child override");
    assert!(hub.set_project_account(Provider::Claude, "relative".as_ref(), Some(&main)).is_err());
    assert!(hub.set_project_account(Provider::Claude, "/work/app".as_ref(), Some("/unknown".as_ref())).is_err());
}

/// D459: Claude Code on OpenRouter is on none of the person's accounts —
/// started on OpenRouter's key (its mark), or by hand in OpenRouter's
/// folder — so no choice moves it, no automatic switch enrols it, and it
/// alone does not have the usage asked.
#[test]
fn claude_on_openrouter_follows_no_account_choice() {
    use molf_agents::{Agent, HookEvent, Signal};
    use molf_proto::{Account, Limit, Provider, SessionId, Usage, UsageReport};
    let temp = tempfile::tempdir().unwrap();
    let hub = hub(&temp);
    let main = temp.path().join(".claude");
    let other = temp.path().join(".claude-other");
    let openrouter = crate::openrouter::config_dir(&temp.path().join("state"));
    let list = [main.clone(), other.clone()]
        .into_iter()
        .map(|dir| Account { dir: dir.into(), email: None, plan: None, default: false, usage: Usage::default() })
        .collect::<Vec<_>>();
    hub.publish_accounts(Provider::Claude, list.clone(), Some((main.clone(), false)));
    let marked = crate::openrouter::Profile::OpenRouter { model: "m".into(), small_model: "s".into() };
    let sessions = [
        (1, main.join("projects/p/c.jsonl"), None),
        (2, openrouter.join("projects/p/c.jsonl"), Some(marked)),
        (3, openrouter.join("projects/p/c.jsonl"), None),
    ];
    for (id, transcript, profile) in sessions {
        let entry = crate::entry::Entry::new(
            SessionId(id),
            crate::entry::Meta { cwd: crate::cwd::CwdTrack::new("/work/app".into()), profile, ..Default::default() },
        );
        for signal in [Signal::Started, Signal::Conversation { id: id.to_string(), transcript }, Signal::Working] {
            entry.meta.lock().unwrap().agent.apply(
                &HookEvent { session: id, incarnation: 0, agent: Agent::Claude, run: format!("{id}-1"), signal },
                false,
            );
        }
        let mut registry = hub.registry.lock().unwrap();
        registry.register(entry.clone());
        registry.list(entry.id);
    }
    let moving = || {
        let shown = hub.accounts.claude.shown.lock().unwrap();
        let mut ids: Vec<_> = shown.moves.iter().map(|m| m.session.0).collect();
        ids.sort();
        ids
    };
    hub.set_account(Provider::Claude, &other).unwrap();
    assert_eq!(moving(), [1], "only the person's own Claude Code follows the host's choice");
    hub.set_account(Provider::Claude, &main).unwrap();
    assert!(moving().is_empty());
    hub.set_project_account(Provider::Claude, "/work/app".as_ref(), Some(&other)).unwrap();
    assert_eq!(moving(), [1], "nor a folder's");
    hub.set_project_account(Provider::Claude, "/work/app".as_ref(), None).unwrap();
    assert!(moving().is_empty());

    let now = crate::accounts::automatic::now();
    let used = list
        .into_iter()
        .enumerate()
        .map(|(i, mut account)| {
            account.usage.report = Some(UsageReport {
                at: now,
                five_hour: Some(Limit { percent: if i == 0 { 95.0 } else { 10.0 }, resets_at: Some(now + 3600) }),
                seven_day: Some(Limit { percent: 10.0, resets_at: Some(now + 86400) }),
                scoped: Vec::new(),
            });
            account
        })
        .collect();
    hub.publish_accounts(Provider::Claude, used, Some((main.clone(), false)));
    let shown = hub.accounts.claude.shown.lock().unwrap().clone();
    let switch = shown.automatic.expect("switched away from the spent account");
    let enrolled: Vec<u64> = switch.moves.iter().map(|m| m.session.0).collect();
    assert_eq!(enrolled, [1], "OpenRouter's runs are on no account to switch from");
    assert_eq!(moving(), [1]);

    assert!(hub.automatic_usage_needed(Provider::Claude));
    hub.registry.lock().unwrap().remove(SessionId(1));
    assert!(!hub.automatic_usage_needed(Provider::Claude), "OpenRouter alone spends no account");
}

/// D296, D459: a restart makes OpenRouter's environment again from the
/// session's mark, whatever `--model` its run kept. A `--model opus` of the
/// Claude Code line before the model picked — Claude Code ran on the last
/// — never gets into the tiers, where it would have `/model` and subagents
/// send Claude's ids through OpenRouter on the person's key. A run in
/// OpenRouter's folder with no mark comes back on its last `--model` only
/// when that is one of OpenRouter's, and as a shell otherwise.
#[test]
fn openrouter_comes_back_on_the_models_of_its_mark() {
    use crate::{
        keep::{KeptClaude, KeptSession},
        openrouter::Profile,
    };
    const PRO: &str = "~deepseek/deepseek-pro-latest";
    const FLASH: &str = "~deepseek/deepseek-flash-latest";
    let temp = tempfile::tempdir().unwrap();
    let integrations = temp.path().join("state/integrations");
    std::fs::create_dir_all(&integrations).unwrap();
    let stored =
        serde_json::json!({ "token": "sk-or-v1-fake", "base_url": "http://127.0.0.1:9/api", "verified": true });
    std::fs::write(integrations.join("openrouter.json"), stored.to_string()).unwrap();
    let hub = hub(&temp);
    let dir = crate::openrouter::config_dir(&temp.path().join("state"));
    let kept = |resume: &[&str], profile: Option<Profile>| KeptSession {
        id: 7,
        name: None,
        cwd: temp.path().to_path_buf(),
        pinned: false,
        program: None,
        args: Vec::new(),
        claude: Some(KeptClaude { account: dir.clone(), resume: resume.iter().map(|w| w.to_string()).collect() }),
        queue: Default::default(),
        mid_turn: false,
        profile,
    };
    let tiers = |kept: &KeptSession| -> Option<Vec<String>> {
        let (env, _) = hub.openrouter_revival(kept).expect("OpenRouter's")?;
        let get = |name: &str| env.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone()).unwrap();
        Some(
            [
                "ANTHROPIC_MODEL",
                "ANTHROPIC_DEFAULT_FABLE_MODEL",
                "ANTHROPIC_DEFAULT_OPUS_MODEL",
                "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "CLAUDE_CODE_SUBAGENT_MODEL",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            ]
            .map(get)
            .to_vec(),
        )
    };
    let all = |model: &str, small: &str| Some([model, model, model, model, model, small].map(str::to_string).to_vec());

    let marked = Profile::OpenRouter { model: PRO.into(), small_model: FLASH.into() };
    let resumed = ["--resume", "x", "--model", "opus", "--dangerously-skip-permissions", "--model", PRO];
    let back = kept(&resumed, Some(marked.clone()));
    assert_eq!(tiers(&back), all(PRO, FLASH), "the mark's models, not the Claude Code line's opus");
    let (_, profile) = hub.openrouter_revival(&back).unwrap().unwrap();
    assert_eq!(profile, marked, "and the mark kept as it was");
    let by_hand = kept(&["--resume", "x", "--model", "sonnet"], Some(marked.clone()));
    assert_eq!(tiers(&by_hand), all(PRO, FLASH), "a `claude --model sonnet` typed in it ran on the mark's model");

    // Without a mark: its last model, if it is OpenRouter's.
    let unmarked = kept(&["--resume", "x", "--model", "opus", "--model", "deepseek/deepseek-v3.2"], None);
    assert_eq!(tiers(&unmarked), all("deepseek/deepseek-v3.2", "deepseek/deepseek-v3.2"));
    for claudes in
        [&["--resume", "x", "--model", "opus"][..], &["--resume", "x", "--model=claude-opus-4-1"], &["--resume", "x"]]
    {
        assert_eq!(hub.openrouter_revival(&kept(claudes, None)), Some(None), "a shell: {claudes:?}");
    }
    let mut elsewhere = kept(&["--resume", "x", "--model", "opus"], None);
    elsewhere.claude.as_mut().unwrap().account = temp.path().join(".claude");
    assert_eq!(hub.openrouter_revival(&elsewhere), None, "the person's own account's: none of OpenRouter's business");
}
