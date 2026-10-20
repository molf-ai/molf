//! The wire contract, in both encodings (PR2, PR6, PR8, PR12; TS6).

use molf_proto::*;
use serde_json::json;

const BOTH: [Encoding; 2] = [Encoding::Json, Encoding::MessagePack];

fn session() -> SessionInfo {
    SessionInfo {
        id: SessionId(0x1f_ffff_ffff_ffff),
        incarnation: 2,
        name: "build".into(),
        user_name: None,
        cwd: WirePath::from("/home/user/project"),
        title: "zsh".into(),
        cols: 120,
        rows: 40,
        lifecycle: Lifecycle::Failed { reason: "no such file".into() },
        agent: Some(AgentInfo {
            background: 0,
            name: "claude".into(),
            state: AgentState::Waiting,
            what: Some("permission".into()),
            seen: false,
        }),
        pinned: false,
        repo: None,
        ports: None,
        port_details: None,
        queued: Vec::new(),
        last_reply: None,
    }
}

fn round_trip<T>(value: &T) -> Vec<T>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    BOTH.iter().map(|e| e.decode(&e.encode(value).unwrap()).unwrap()).collect()
}

#[test]
fn project_accounts_are_additive_and_round_trip_in_both_encodings() {
    let old = json!({"list": [], "active": "/h/.claude", "moves": []});
    for encoding in BOTH {
        let accounts: Accounts = encoding.decode(&encoding.encode(&old).unwrap()).unwrap();
        assert!(accounts.folders.projects.is_empty() && accounts.folders.project_limits.is_empty());
        let call = json!({"call":"set_project_account", "folder":"/work/app"});
        let call: Call = encoding.decode(&encoding.encode(&call).unwrap()).unwrap();
        assert!(matches!(call, Call::SetProjectAccount { provider: Provider::Claude, account: None, .. }));
    }
    let mut accounts = Accounts::default();
    accounts.folders.projects.push(ProjectAccount { folder: "/work/app".into(), account: "/h/.claude-b".into() });
    for back in round_trip(&accounts) {
        assert_eq!(back, accounts);
    }
    for account in [None, Some(WirePath::from("/h/.claude-b"))] {
        let call = Call::SetProjectAccount {
            provider: Provider::Claude,
            folder: "/work/app".into(),
            account: account.clone(),
        };
        for back in round_trip(&call) {
            assert!(matches!(back, Call::SetProjectAccount { account: actual, .. } if actual == account));
        }
    }
}

#[test]
fn both_encodings_carry_the_same_values() {
    let message = ServerMessage::Reply(Reply { id: 7, result: CallResult::Sessions { sessions: vec![session()] } });
    for back in round_trip(&message) {
        let ServerMessage::Reply(Reply { id: 7, result: CallResult::Sessions { sessions, .. } }) = back else {
            panic!("shape changed")
        };
        assert_eq!(sessions, vec![session()]);
    }
}

/// Window and daemon are one build (D99): a kind nobody here knows is a
/// broken peer, and the frame that carries it is an error on either side.
#[test]
fn a_kind_nobody_knows_is_an_error_on_either_side() {
    let call = json!({"t": "request", "id": 41, "call": {"call": "teleport", "where": "mars"}});
    let message = json!({"t": "telepathy", "thought": "hello"});
    for encoding in BOTH {
        for text in [&call, &message] {
            let bytes = encoding.encode(text).unwrap();
            assert!(encoding.decode::<ClientMessage>(&bytes).is_err());
        }
    }
}

/// The daemon's envelopes have no `Unknown` (D99, D113): the window is the
/// same build, and a kind it does not know is a broken peer, not a newer one.
#[test]
fn a_server_message_of_an_unknown_kind_is_an_error() {
    let update = json!({"t": "update", "body": {"update": "weather", "body": {"rain": true}}});
    let telepathy = json!({"t": "telepathy", "body": {"thought": "hello"}});
    for encoding in BOTH {
        for text in [&update, &telepathy] {
            let bytes = encoding.encode(text).unwrap();
            assert!(encoding.decode::<ServerMessage>(&bytes).is_err());
        }
    }
}

/// The body of a server message is read in place, not buffered first:
/// the kind comes before the body (D113).
#[test]
fn a_server_message_puts_its_kind_before_its_body() {
    let message = ServerMessage::Update(Update::SessionRemoved { session: SessionId(3) });
    assert_eq!(
        serde_json::to_string(&message).unwrap(),
        r#"{"t":"update","body":{"update":"session_removed","body":{"session":3}}}"#
    );
}

/// A known call with a body of the wrong shape is an error too (PR6).
#[test]
fn a_known_call_with_a_malformed_body_is_an_error() {
    let text = json!({"t": "request", "id": 1, "call": {"call": "resize", "session": "seven", "cols": 80, "rows": 24}});
    for encoding in BOTH {
        let bytes = encoding.encode(&text).unwrap();
        assert!(encoding.decode::<ClientMessage>(&bytes).is_err());
    }
}

#[test]
fn an_unknown_field_is_ignored_and_a_missing_one_is_an_error() {
    let hello = json!({"t": "hello", "body": {
        "daemon_version": "0.1.0", "run": "r1", "uptime_secs": 3,
        "machine": {"hostname": "h", "name": "h", "os": "linux", "home": null, "daemon_file": "/d", "shells": [], "login_shell": "/bin/sh"},
        "from_the_future": {"x": 1}
    }});
    for encoding in BOTH {
        let bytes = encoding.encode(&hello).unwrap();
        let ServerMessage::Hello(hello) = encoding.decode::<ServerMessage>(&bytes).unwrap() else { panic!() };
        assert_eq!(hello.run, "r1");
    }
    // No defaults stand in for what the other side always sends: window and
    // daemon are one build, and a field that is absent means a peer of some
    // other build, which must fail loudly rather than read as zero.
    let without_run = json!({"t": "hello", "body": {"daemon_version": "0.1.0", "uptime_secs": 3}});
    for encoding in BOTH {
        let bytes = encoding.encode(&without_run).unwrap();
        assert!(encoding.decode::<ServerMessage>(&bytes).is_err());
    }
}

#[test]
fn every_error_code_round_trips_and_a_code_nobody_knows_is_an_error() {
    let codes = [
        ErrorCode::NoSuchSession,
        ErrorCode::StaleIncarnation,
        ErrorCode::Stale,
        ErrorCode::Missing,
        ErrorCode::TooLarge,
        ErrorCode::Unsupported,
        ErrorCode::Refused,
        ErrorCode::Failed,
        ErrorCode::Unknown,
    ];
    for code in codes {
        let error = CallError::mismatch(code, 3u32, 4u32).with_message("diagnostic");
        for back in round_trip(&error) {
            assert_eq!(back, error);
        }
    }
    let future = json!({"code": "quantum_decoherence"});
    for encoding in BOTH {
        let bytes = encoding.encode(&future).unwrap();
        assert!(encoding.decode::<CallError>(&bytes).is_err(), "not a code, not a guess");
    }
    let refused = CallError::refused(RefusedReason::QueueFull);
    assert_eq!(
        serde_json::to_value(&refused).unwrap(),
        json!({"code": "refused", "details": {"reason": "queue_full"}})
    );
}

#[test]
fn the_daemon_state_and_its_changes_round_trip_and_a_problem_nobody_knows_is_an_error() {
    let problems = vec![
        DaemonProblem::NetListen { listen: "*:7600".into(), detail: "a wildcard".into() },
        DaemonProblem::NetListen { listen: "wlan0:7600".into(), detail: "port taken".into() },
    ];
    let state = DaemonState {
        sessions: vec![session()],
        problems: problems.clone(),
        voice: true,
        name: "studio".into(),
        extra_keys: Some(vec![vec![ExtraKey { key: "ESC".into(), popup: None }]]),
        accounts: Some(accounts()),
        integrations: None,
        codex_accounts: Some(Accounts::default()),
        restarted: None,
    };
    let message = ServerMessage::Reply(Reply { id: 3, result: CallResult::State(state.clone()) });
    for back in round_trip(&message) {
        let ServerMessage::Reply(Reply { id: 3, result: CallResult::State(back) }) = back else {
            panic!("shape changed")
        };
        assert_eq!(back, state);
    }
    // A part left out is a part unchanged, in both encodings: not a default.
    let change = StateChange { problems: Some(problems), name: Some("studio".into()), ..Default::default() };
    let update = ServerMessage::Update(Update::StateChanged(change.clone()));
    for back in round_trip(&update) {
        let ServerMessage::Update(Update::StateChanged(back)) = back else { panic!("shape changed") };
        assert_eq!(back, change);
        assert_eq!((back.voice, back.extra_keys, back.accounts), (None, None, None));
    }
    let future = json!({"t": "update", "body": {"update": "state_changed", "body": {"problems": [{"kind": "disk_on_fire", "how": "badly"}]}}});
    for encoding in BOTH {
        let bytes = encoding.encode(&future).unwrap();
        assert!(encoding.decode::<ServerMessage>(&bytes).is_err());
    }
}

#[test]
fn input_is_positional_and_a_paste_stays_a_byte_string() {
    let paste =
        ClientMessage::Input { input: Input(9, SessionId(5), 2, InputEvent::Paste { data: vec![b'l', b's', b'\n'] }) };
    let packed = Encoding::MessagePack.encode(&paste).unwrap();
    assert!(packed.windows(3).any(|w| w == b"ls\n"), "bytes, not an array of numbers");
    for back in round_trip(&paste) {
        let ClientMessage::Input { input } = back else { panic!() };
        assert_eq!((input.input_id(), input.session(), input.incarnation()), (9, SessionId(5), 2));
        assert_eq!(input.event(), &InputEvent::Paste { data: b"ls\n".to_vec() });
    }

    let key = Input(
        1,
        SessionId(5),
        1,
        InputEvent::Key(KeyInput { key: "c".into(), mods: mods::CTRL, text: None, action: KeyAction::Release }),
    );
    for back in round_trip(&key) {
        assert_eq!(back, key);
    }
    let value = serde_json::to_value(&key).unwrap();
    assert!(value.is_array(), "the envelope is a tuple: {value}");

    // A kind of input nobody here knows is an error, like any other kind.
    let future = json!([2, 5, 1, {"k": "gesture", "fingers": 3}]);
    for encoding in BOTH {
        let bytes = encoding.encode(&future).unwrap();
        assert!(encoding.decode::<Input>(&bytes).is_err());
    }
}

#[test]
fn an_input_rejection_names_the_input_it_is_about() {
    let update = ServerMessage::Update(Update::InputRejected {
        input_id: 77,
        session: SessionId(5),
        incarnation: 1,
        error: CallError::new(ErrorCode::StaleIncarnation),
    });
    for back in round_trip(&update) {
        let ServerMessage::Update(Update::InputRejected { input_id, error, .. }) = back else { panic!() };
        assert_eq!(input_id, 77);
        assert_eq!(error.code, ErrorCode::StaleIncarnation);
    }
}

#[test]
fn a_screen_delta_with_links_and_attributes_round_trips() {
    let delta = ScreenDelta {
        session: SessionId(1),
        incarnation: 4,
        generation: 9,
        cols: Some(80),
        rows_total: Some(24),
        full: true,
        scroll: -2,
        around: vec![Around(75, std::sync::Arc::from(vec![Span::plain("above")]))],
        rows: vec![Row(
            0,
            std::sync::Arc::from(vec![
                Span::plain("plain "),
                Span {
                    text: "link".into(),
                    fg: Some(Colour::Rgb(0xff0000)),
                    bg: Some(Colour::Ansi(4)),
                    attrs: attrs::BOLD | attrs::UNDERLINE,
                    link: Some("https://example.com".into()),
                    cells: Cells::Narrow,
                },
                Span { text: "日本".into(), cells: Cells::Wide, ..Span::default() },
                Span { text: "❤\u{fe0f}".into(), cells: Cells::Cluster { wide: true }, ..Span::default() },
            ]),
        )],
        cursor: Some(Cursor::Shown { at: Cell { col: 3, row: 0 }, shape: Some(CursorShape::Bar), blink: true }),
        colours: Some((Some(0xc0c0c0), None)),
        scrollback: Some(Scrollbar { total: 100, offset: 76, len: 24 }),
        history_revision: Some(7),
        mouse: Some(true),
        bracketed_paste: Some(true),
    };
    for back in round_trip(&delta) {
        assert_eq!(back, delta);
    }
}

#[test]
fn the_cursor_is_empty_when_hidden_and_four_numbers_when_shown() {
    let shown = Cursor::Shown { at: Cell { col: 2, row: 0 }, shape: Some(CursorShape::Bar), blink: true };
    assert_eq!(serde_json::to_value(shown).unwrap(), json!([2, 0, 2, 1]));
    assert_eq!(serde_json::to_value(Cursor::Hidden).unwrap(), json!([]));
    for back in round_trip(&shown) {
        assert_eq!(back, shown);
    }
    for wrong in [json!([2, 0]), json!([2, 0, 9, 0]), json!([2, 0, 0, 0, 0])] {
        assert!(serde_json::from_value::<Cursor>(wrong.clone()).is_err(), "{wrong}");
    }
}

/// A narrow span goes out in five elements, so the common case costs nothing;
/// geometry is a sixth only when there is something to say.
#[test]
fn a_span_has_a_sixth_element_only_for_geometry() {
    assert_eq!(serde_json::to_value(Span::plain("ls")).unwrap(), json!(["ls", null, null, 0, null]));
    let wide = Span { text: "日".into(), cells: Cells::Wide, ..Span::default() };
    assert_eq!(serde_json::to_value(&wide).unwrap(), json!(["日", null, null, 0, null, 1]));
    let unknown = json!(["x", null, null, 0, null, 9]);
    assert!(serde_json::from_value::<Span>(unknown).is_err(), "a geometry nobody defined is an error, not a guess");
    let seventh = json!(["x", null, null, 0, null, 1, 0]);
    assert!(serde_json::from_value::<Span>(seventh).is_err());
}

/// A span's link survives both encodings; that a row whose link alone
/// changed is sent at all is the tracker's
/// (`a_row_where_only_the_link_changed_travels_in_the_delta`).
#[test]
fn a_link_survives_both_encodings() {
    let row = std::sync::Arc::from(vec![Span {
        text: "x".into(),
        link: Some("https://example.com".into()),
        ..Span::default()
    }]);
    let delta = ScreenDelta {
        session: SessionId(1),
        incarnation: 1,
        generation: 1,
        cols: Some(80),
        rows_total: Some(1),
        full: true,
        scroll: 0,
        rows: vec![Row(0, row)],
        around: Vec::new(),
        cursor: None,
        colours: None,
        scrollback: None,
        history_revision: None,
        mouse: None,
        bracketed_paste: None,
    };
    for back in round_trip(&delta) {
        assert_eq!(back.rows[0].1[0].link.as_deref(), Some("https://example.com"));
    }
}

#[test]
fn a_pin_names_the_session_and_the_side() {
    let call = ClientMessage::Request(Request { id: 2, call: Call::SetPinned { session: SessionId(3), pinned: true } });
    for back in round_trip(&call) {
        let ClientMessage::Request(Request { call: Call::SetPinned { session, pinned }, .. }) = back else { panic!() };
        assert_eq!((session, pinned), (SessionId(3), true));
    }
}

fn accounts() -> Accounts {
    let limit = |percent, resets_at| Limit { percent, resets_at };
    Accounts {
        automatic: None,
        auto_switch_blocked: None,
        folders: Default::default(),
        list: vec![
            Account {
                dir: WirePath::from("/home/user/.claude"),
                email: Some("me@example.com".into()),
                plan: None,
                default: true,
                usage: Usage {
                    report: Some(UsageReport {
                        at: 1_790_000_000,
                        five_hour: Some(limit(37.5, Some(1_790_003_600))),
                        seven_day: Some(limit(81.0, None)),
                        scoped: vec![ScopedLimit { name: "Fable".into(), limit: limit(12.0, Some(1_790_500_000)) }],
                    }),
                    problem: Some(UsageProblem::Refused { status: 429 }),
                },
            },
            Account {
                dir: WirePath::from("/home/user/.claude-secondary"),
                email: None,
                plan: Some("max".into()),
                default: false,
                usage: Usage { report: None, problem: Some(UsageProblem::NoCredentials) },
            },
        ],
        active: WirePath::from("/home/user/.claude-secondary"),
        moves: vec![
            Move { session: SessionId(7), state: MoveState::AfterTurn },
            Move { session: SessionId(8), state: MoveState::Moving },
            Move {
                session: SessionId(9),
                state: MoveState::Failed { why: MoveFailure::Copy { detail: "full".into() } },
            },
            Move { session: SessionId(10), state: MoveState::Failed { why: MoveFailure::NoShell } },
        ],
    }
}

/// The accounts of a host (D295): the whole state round-trips in both
/// encodings, a change carries it whole, and a state nobody knows is an
/// error rather than a guess.
#[test]
fn the_accounts_and_their_moves_round_trip() {
    let change =
        ServerMessage::Update(Update::StateChanged(StateChange { accounts: Some(accounts()), ..Default::default() }));
    for back in round_trip(&change) {
        let ServerMessage::Update(Update::StateChanged(back)) = back else { panic!("shape changed") };
        assert_eq!(back.accounts, Some(accounts()));
        assert_eq!((back.problems, back.voice, back.name), (None, None, None));
    }
    // What is not known is not on the wire at all, in either encoding.
    let bare = Usage::default();
    assert_eq!(serde_json::to_value(&bare).unwrap(), json!({}));
    let future = json!({"session": 3, "state": {"state": "teleported"}});
    for encoding in BOTH {
        let bytes = encoding.encode(&future).unwrap();
        assert!(encoding.decode::<Move>(&bytes).is_err());
    }
}

#[test]
fn choosing_an_account_and_asking_its_usage_are_calls() {
    let calls = [
        Call::SetAccount { dir: WirePath::from("/home/user/.claude-secondary"), provider: Provider::Claude },
        Call::SetAccount { dir: WirePath::from("/home/user/.codex-work"), provider: Provider::Codex },
        Call::RefreshUsage,
        Call::AddAccount { provider: Provider::Codex, name: "work".into(), title: None, cols: 100, rows: 30 },
        Call::AddAccount {
            provider: Provider::Claude,
            name: "team".into(),
            title: Some("Claude Code login: team".into()),
            cols: 100,
            rows: 30,
        },
    ];
    for call in calls {
        let message = ClientMessage::Request(Request { id: 5, call: call.clone() });
        for back in round_trip(&message) {
            let ClientMessage::Request(Request { id: 5, call: back }) = back else { panic!("shape changed") };
            assert_eq!(format!("{back:?}"), format!("{call:?}"));
        }
    }
    assert_eq!(
        serde_json::to_value(Call::SetAccount { dir: WirePath::from("/h/.codex"), provider: Provider::Codex }).unwrap(),
        json!({"call": "set_account", "dir": "/h/.codex", "provider": "codex"})
    );
    // Whose account is never guessed (PR1): a choice without it is an
    // error, not Claude Code's by default.
    assert!(serde_json::from_value::<Call>(json!({"call": "set_account", "dir": "/h/.claude"})).is_err());
}

/// Codex's accounts beside Claude Code's (D370): a part of the state and of
/// a change of their own, absent when there is nothing to say.
#[test]
fn the_codex_accounts_are_a_part_of_their_own() {
    let mut codex = accounts();
    codex.moves.clear();
    codex.list[0].usage.problem = Some(UsageProblem::ApiKey);
    let change = StateChange::of_accounts(Provider::Codex, codex.clone());
    assert_eq!((change.accounts.as_ref(), change.accounts_of(Provider::Codex)), (None, Some(&codex)));
    for back in round_trip(&ServerMessage::Update(Update::StateChanged(change.clone()))) {
        let ServerMessage::Update(Update::StateChanged(back)) = back else { panic!("shape changed") };
        assert_eq!(back, change);
    }
    let bare = serde_json::to_value(StateChange { voice: Some(true), ..Default::default() }).unwrap();
    assert_eq!(bare, json!({"voice": true}), "no codex part when there is none");
    let state = DaemonState { codex_accounts: Some(codex.clone()), ..Default::default() };
    assert_eq!((state.accounts_of(Provider::Claude), state.accounts_of(Provider::Codex)), (None, Some(&codex)));
}

#[test]
fn an_account_name_is_a_plain_word_and_never_a_backup() {
    // Letters that happen to spell `bak` inside a word are no backup (D377).
    for good in ["work", "b", "my_work-2", "W0rk", "kebab", "baker", "bakery"] {
        assert!(account_name_ok(good) && new_account_name_ok(good), "{good}");
    }
    let backups = ["bak", "old-backup", "Backup", "backup-2026", "secondary_bak", "work-bak2", "mybackups", "x-BAK"];
    for bad in backups.into_iter().chain(["", "x.bak", "a b", "a/b", "..", "ü"]) {
        assert!(!account_name_ok(bad) && !new_account_name_ok(bad), "{bad}");
    }
    let long = "a".repeat(NEW_ACCOUNT_NAME_MAX + 1);
    assert!(account_name_ok(&long) && !new_account_name_ok(&long), "found on disk, yes; made anew, no");
}

/// D351: what a host knows of a repository's worktrees — every fact
/// optional, an unknown one left out — and the call that asks it, `paths`
/// left out when it asks for every worktree.
#[test]
fn the_facts_of_worktrees_round_trip_and_say_only_what_is_known() {
    let facts = RepoFacts {
        repo: WirePath::from("/home/user/app"),
        default: "origin/main".into(),
        remotes: true,
        worktrees: vec![
            WorktreeFacts {
                path: WirePath::from("/home/user/app"),
                branch: Some("main".into()),
                main: true,
                committed: Some(1_760_000_000),
                subject: Some("Start".into()),
                merged: false,
                upstream: Some(Upstream { name: "origin/main".into(), ahead: 0, behind: 2, gone: false }),
                unpushed: Some(0),
                changes: Some(1),
                sessions: 1,
                used: Some(1_760_000_100),
                locked: false,
                prunable: false,
            },
            WorktreeFacts {
                path: WirePath::from("/home/user/app-old"),
                branch: None,
                main: false,
                committed: None,
                subject: None,
                merged: false,
                upstream: None,
                unpushed: None,
                changes: None,
                sessions: 0,
                used: None,
                locked: false,
                prunable: true,
            },
        ],
    };
    let message = ServerMessage::Reply(Reply { id: 9, result: CallResult::WorktreeFacts(facts.clone()) });
    for back in round_trip(&message) {
        let ServerMessage::Reply(Reply { result: CallResult::WorktreeFacts(back), .. }) = back else {
            panic!("shape changed")
        };
        assert_eq!(back, facts);
    }
    assert_eq!(
        serde_json::to_value(&facts.worktrees[1]).unwrap(),
        json!({"path": "/home/user/app-old", "prunable": true}),
        "nothing unknown is said"
    );
    let every = Call::WorktreeFacts { folder: WirePath::from("/home/user/app"), paths: Vec::new() };
    assert_eq!(serde_json::to_value(&every).unwrap(), json!({"call": "worktree_facts", "folder": "/home/user/app"}));
    let one = json!({"call": "worktree_facts", "folder": "/a", "paths": ["/a-x"]});
    let Call::WorktreeFacts { paths, .. } = serde_json::from_value(one).unwrap() else { panic!("shape changed") };
    assert_eq!(paths, [WirePath::from("/a-x")]);
}

#[test]
fn port_attribution_is_additive_in_both_encodings() {
    // The fields an older window reads remain numeric; unknown fields are
    // ignored by serde's named maps in both wire encodings.
    #[derive(serde::Deserialize)]
    struct OldSession {
        id: SessionId,
        ports: Option<Box<Vec<u16>>>,
    }
    let mut info = session();
    info.ports = Some(Box::new(vec![3000, 4000]));
    info.port_details = Some(Box::new(vec![
        ListeningPort { port: 3000, detached: false },
        ListeningPort { port: 4000, detached: true },
    ]));
    info.queued = vec![QueuedMessage { id: 42, preview: "next 🦀".into(), delivery_failed: false }];
    info.last_reply = Some("Finished 🦀".into());
    for encoding in BOTH {
        let bytes = encoding.encode(&info).unwrap();
        let old: OldSession = encoding.decode(&bytes).unwrap();
        assert_eq!(old.id, info.id);
        assert_eq!(old.ports, info.ports);
        assert_eq!(encoding.decode::<SessionInfo>(&bytes).unwrap(), info);

        let mut legacy = serde_json::to_value(&info).unwrap();
        legacy.as_object_mut().unwrap().remove("port_details");
        let back: SessionInfo = encoding.decode(&encoding.encode(&legacy).unwrap()).unwrap();
        assert_eq!(back.ports(), [3000, 4000]);
        assert!(back.port_details.is_none());
        assert_eq!(back.queued, info.queued);
        assert_eq!(back.last_reply, info.last_reply);
        let detail: ListeningPort = encoding.decode(&encoding.encode(&json!({"port": 3000})).unwrap()).unwrap();
        assert!(!detail.detached);
    }
}

#[test]
fn queue_preview_and_automatic_switch_fields_are_additive_in_both_encodings() {
    let mut old_session = serde_json::to_value(session()).unwrap();
    old_session.as_object_mut().unwrap().remove("queued");
    old_session.as_object_mut().unwrap().remove("last_reply");
    let mut old_accounts = serde_json::to_value(accounts()).unwrap();
    old_accounts.as_object_mut().unwrap().remove("automatic");
    old_accounts.as_object_mut().unwrap().remove("auto_switch_blocked");
    for encoding in BOTH {
        let back: SessionInfo = encoding.decode(&encoding.encode(&old_session).unwrap()).unwrap();
        assert!(back.queued.is_empty());
        assert_eq!(back.last_reply, None);
        let back: Accounts = encoding.decode(&encoding.encode(&old_accounts).unwrap()).unwrap();
        assert!(back.automatic.is_none() && back.auto_switch_blocked.is_none());
    }
    let mut info = session();
    info.queued = vec![QueuedMessage { id: 42, preview: "next 🦀".into(), delivery_failed: false }];
    info.last_reply = Some("Finished 🦀".into());
    for back in round_trip(&info) {
        assert_eq!(back, info);
    }
    let mut state = accounts();
    state.automatic = Some(AutomaticSwitch {
        moves: Box::default(),
        from: WirePath::from("/a"),
        to: WirePath::from("/b"),
        window: UsageWindow::SevenDay,
        percent: 95.5,
        at: 123,
    });
    state.auto_switch_blocked = Some(AutoSwitchBlocked { window: UsageWindow::FiveHour, percent: 98.0 });
    for back in round_trip(&state) {
        assert_eq!(back, state);
    }
    for call in [
        Call::Enqueue { session: SessionId(7), incarnation: 2, text: "next\n🦀".into(), attachments: Vec::new() },
        Call::Dequeue { session: SessionId(7), id: 42 },
    ] {
        for back in round_trip(&call) {
            assert_eq!(serde_json::to_value(back).unwrap(), serde_json::to_value(&call).unwrap());
        }
    }
    for back in round_trip(&CallResult::Enqueued { id: 42 }) {
        assert!(matches!(back, CallResult::Enqueued { id: 42 }));
    }
}

#[test]
fn submit_and_enqueue_share_additive_attachments_in_both_encodings() {
    let attachments = vec![Attachment { at: 4, path: WirePath::from("/r/1.png") }];
    for kind in ["submit", "enqueue"] {
        let old = json!({"call": kind, "session": 7, "incarnation": 2, "text": "see 🦀"});
        for encoding in BOTH {
            let call: Call = encoding.decode(&encoding.encode(&old).unwrap()).unwrap();
            match &call {
                Call::Submit { attachments, .. } | Call::Enqueue { attachments, .. } => assert!(attachments.is_empty()),
                _ => panic!("another call"),
            }
            assert_eq!(serde_json::to_value(&call).unwrap(), old);
            let mut with = old.clone();
            with["attachments"] = serde_json::to_value(&attachments).unwrap();
            let call: Call = encoding.decode(&encoding.encode(&with).unwrap()).unwrap();
            let back: Call = encoding.decode(&encoding.encode(&call).unwrap()).unwrap();
            match back {
                Call::Submit { attachments: back, text, .. } | Call::Enqueue { attachments: back, text, .. } => {
                    assert_eq!(back, attachments);
                    assert_eq!(text, "see 🦀");
                }
                _ => panic!("another call"),
            }
        }
    }
}

#[test]
fn uploads_and_queued_delivery_calls_coexist_in_both_encodings() {
    for call in [
        Call::Upload(Upload {
            session: SessionId(7),
            upload: 3,
            name: "pic.png".into(),
            size: 4,
            offset: 0,
            bytes: vec![0x89, b'P', b'N', b'G'],
        }),
        Call::Dequeue { session: SessionId(7), id: 42 },
        Call::PrepareTranscribe,
    ] {
        for back in round_trip(&call) {
            assert_eq!(serde_json::to_value(back).unwrap(), serde_json::to_value(&call).unwrap());
        }
    }
    for back in round_trip(&CallResult::Uploaded { path: WirePath::from("/r/1.png") }) {
        assert!(matches!(back, CallResult::Uploaded { path } if path == WirePath::from("/r/1.png")));
    }
}

/// D432: the × on a port's chip is a call of its own, and why it stopped
/// nothing is typed — the window's words, the system's quoted.
#[test]
fn stopping_a_port_is_a_call_and_its_refusal_is_typed() {
    let call = Call::StopPort { session: SessionId(7), port: 4000 };
    assert_eq!(serde_json::to_value(&call).unwrap(), json!({"call": "stop_port", "session": 7, "port": 4000}));
    for back in round_trip(&call) {
        assert!(matches!(back, Call::StopPort { session: SessionId(7), port: 4000 }));
    }
    for failure in [
        PortFailure::NotListening,
        PortFailure::OwnProcess,
        PortFailure::Signal { message: "Operation not permitted (os error 1)".into() },
        PortFailure::Survived,
    ] {
        let error = CallError::port(failure.clone());
        for back in round_trip(&error) {
            assert_eq!(back.port_failure(), Some(&failure));
            assert_eq!(back.code, ErrorCode::Failed);
        }
    }
    assert_eq!(
        serde_json::to_value(CallError::port(PortFailure::OwnProcess)).unwrap(),
        json!({"code": "failed", "details": {"port": {"why": "own_process"}}})
    );
    assert_eq!(CallError::failed("x").port_failure(), None, "absent where nothing was said");
}

/// D444: a conversation is deleted by what the list said of it or by the
/// session its agent is in, put back by the trash's name for it, and why
/// nothing happened is typed.
#[test]
fn deleting_a_conversation_names_it_or_its_session_and_its_refusal_is_typed() {
    let listed = Call::DeleteConversation {
        conversation: WhichConversation::Listed { agent: "claude".into(), id: "c1".into(), config_dir: None },
    };
    assert_eq!(
        serde_json::to_value(&listed).unwrap(),
        json!({"call": "delete_conversation", "conversation": {"of": "listed", "agent": "claude", "id": "c1"}})
    );
    let of_session =
        Call::DeleteConversation { conversation: WhichConversation::Session { session: SessionId(7), incarnation: 2 } };
    let restore = Call::RestoreConversation { trashed: "1790000000-c1".into() };
    for call in [listed, of_session, restore] {
        for back in round_trip(&call) {
            assert_eq!(serde_json::to_value(back).unwrap(), serde_json::to_value(&call).unwrap());
        }
    }
    let deleted = CallResult::ConversationDeleted(DeletedConversation { id: "c1".into(), trashed: "1-c1".into() });
    for back in round_trip(&deleted) {
        assert!(matches!(back, CallResult::ConversationDeleted(d) if d.id == "c1" && d.trashed == "1-c1"));
    }
    for failure in [
        ConversationFailure::Running,
        ConversationFailure::NotFound,
        ConversationFailure::Outside,
        ConversationFailure::Occupied,
        ConversationFailure::NoConversation,
        ConversationFailure::DidNotStop,
        ConversationFailure::Io { said: "Permission denied (os error 13)".into() },
    ] {
        for back in round_trip(&CallResult::ConversationRefused(failure.clone())) {
            assert!(matches!(back, CallResult::ConversationRefused(f) if f == failure));
        }
    }
}

fn tray_feed() -> TrayFeed {
    TrayFeed {
        here: vec![Filed { session: SessionId(4), project: "flof".into() }],
        window: Some(4242),
        hosts: vec![FarHost {
            key: "opolelink".into(),
            name: "opolelink".into(),
            agents: vec![FarAgent {
                session: SessionId(0x1f_ffff_ffff_ffff),
                name: "fix the login flow".into(),
                project: "api".into(),
                agent: AgentInfo {
                    background: 0,
                    name: "claude".into(),
                    state: AgentState::Waiting,
                    what: None,
                    seen: true,
                },
                since: Some(1_790_000_000),
            }],
            account: accounts().list.into_iter().next(),
        }],
    }
}

/// The tray's feed and its one request (D411, D412): both directions
/// round-trip in both encodings, an empty feed is two braces on the wire,
/// and a thing to show that nobody knows is an error, not a guess.
#[test]
fn the_tray_feed_and_what_a_click_shows_round_trip() {
    let update = ServerMessage::Update(Update::TrayFeed(tray_feed()));
    for back in round_trip(&update) {
        let ServerMessage::Update(Update::TrayFeed(back)) = back else { panic!("shape changed") };
        assert_eq!(back, tray_feed());
    }
    let calls = [
        Call::FeedTray(tray_feed()),
        Call::WatchTrayFeed,
        Call::ShowInWindow { what: InWindow::Session { host: Some("opolelink".into()), session: SessionId(7) } },
        Call::ShowInWindow { what: InWindow::Session { host: None, session: SessionId(7) } },
        Call::ShowInWindow { what: InWindow::Settings },
    ];
    for call in calls {
        let message = ClientMessage::Request(Request { id: 9, call: call.clone() });
        for back in round_trip(&message) {
            let ClientMessage::Request(Request { id: 9, call: back }) = back else { panic!("shape changed") };
            assert_eq!(format!("{back:?}"), format!("{call:?}"));
        }
    }
    assert_eq!(serde_json::to_value(TrayFeed::default()).unwrap(), json!({}));
    assert_eq!(
        serde_json::to_value(Call::ShowInWindow { what: InWindow::Session { host: None, session: SessionId(7) } })
            .unwrap(),
        json!({"call": "show_in_window", "what": {"show": "session", "session": 7}})
    );
    let future = json!({"show": "the_moon"});
    for encoding in BOTH {
        let bytes = encoding.encode(&future).unwrap();
        assert!(encoding.decode::<InWindow>(&bytes).is_err());
    }
}

/// D449: a file asked for by the path a terminal shows, its text back with
/// where it was, and a refusal that says why in data, not words.
#[test]
fn reading_a_file_is_a_call_and_its_refusal_is_typed() {
    let call = Call::ReadFile { session: SessionId(7), path: "docs/readme.md".into() };
    assert_eq!(
        serde_json::to_value(&call).unwrap(),
        json!({"call": "read_file", "session": 7, "path": "docs/readme.md"})
    );
    for back in round_trip(&call) {
        assert_eq!(serde_json::to_value(back).unwrap(), serde_json::to_value(&call).unwrap());
    }
    let text = FileText { path: WirePath::from("/srv/app/docs/readme.md"), text: "# Read me\n".into() };
    for back in round_trip(&CallResult::File(text.clone())) {
        assert!(matches!(back, CallResult::File(back) if back == text));
    }
    let path = WirePath::from("/srv/app/docs");
    for failure in [
        FileFailure::NotFound { path: path.clone() },
        FileFailure::NotAFile { path: path.clone() },
        FileFailure::TooLarge { path: path.clone(), size: READ_FILE_MAX + 1 },
        FileFailure::NotText { path: path.clone() },
        FileFailure::Unreadable { path: path.clone(), said: "Permission denied (os error 13)".into() },
    ] {
        assert_eq!(failure.path(), &path);
        for back in round_trip(&CallResult::FileRefused(failure.clone())) {
            assert!(matches!(back, CallResult::FileRefused(f) if f == failure));
        }
    }
}

#[test]
fn automatic_move_completion_is_additive_and_round_trips() {
    let old = json!({"from":"/a", "to":"/b", "window":"five_hour", "percent":95.0, "at":123});
    for encoding in BOTH {
        let event: AutomaticSwitch = encoding.decode(&encoding.encode(&old).unwrap()).unwrap();
        assert!(event.moves.is_empty());
    }
    let mut event: AutomaticSwitch = serde_json::from_value(old).unwrap();
    event.moves =
        vec![AutomaticMove { session: SessionId(1), folder: "/project".into(), continued: Some(true) }].into();
    for back in round_trip(&event) {
        assert_eq!(back, event);
    }
    for back in round_trip(&MoveState::Failed { why: MoveFailure::Startup }) {
        assert_eq!(back, MoveState::Failed { why: MoveFailure::Startup });
    }
}

#[test]
fn restored_continuations_round_trip_and_old_snapshots_have_none() {
    let restored = RestartedSession { event: 42, session: SessionId(7), folder: "/work/project".into() };
    for message in [
        ServerMessage::Reply(Reply {
            id: 1,
            result: CallResult::State(DaemonState {
                restarted: Some(Box::new(vec![restored.clone()])),
                ..Default::default()
            }),
        }),
        ServerMessage::Update(Update::StateChanged(StateChange {
            restarted: Some(vec![restored]),
            ..Default::default()
        })),
    ] {
        for back in round_trip(&message) {
            assert_eq!(serde_json::to_value(back).unwrap(), serde_json::to_value(&message).unwrap());
        }
    }
    let old: DaemonState =
        serde_json::from_value(serde_json::json!({"sessions": [], "problems": [], "voice": false, "name": "host"}))
            .unwrap();
    assert!(old.restarted.is_none());
    let old: StateChange = serde_json::from_str("{}").unwrap();
    assert!(old.restarted.is_none());
}

#[test]
fn background_shell_count_is_additive_in_both_encodings() {
    #[derive(serde::Deserialize)]
    struct OldAgent {
        name: String,
        state: AgentState,
        seen: bool,
    }
    let agent = AgentInfo { name: "claude".into(), state: AgentState::Done, background: 2, what: None, seen: true };
    for encoding in BOTH {
        let bytes = encoding.encode(&agent).unwrap();
        let old: OldAgent = encoding.decode(&bytes).unwrap();
        assert_eq!((old.name.as_str(), old.state, old.seen), ("claude", AgentState::Done, true));
        assert_eq!(encoding.decode::<AgentInfo>(&bytes).unwrap(), agent);
        let mut legacy = serde_json::to_value(&agent).unwrap();
        legacy.as_object_mut().unwrap().remove("background");
        let back: AgentInfo = encoding.decode(&encoding.encode(&legacy).unwrap()).unwrap();
        assert_eq!(back.background, 0);
        assert!(!back.working_in_background());
    }
}
