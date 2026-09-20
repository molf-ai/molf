//! The wire contract, in both encodings (PR2, PR6, PR8, PR12; TS6).

use molf_proto::*;
use serde_json::json;

const BOTH: [Encoding; 2] = [Encoding::Json, Encoding::MessagePack];

fn session() -> SessionInfo {
    SessionInfo {
        id: SessionId(0x1f_ffff_ffff_ffff),
        ordinal: 3,
        incarnation: 2,
        name: "build".into(),
        user_name: None,
        cwd: WirePath::from("/home/user/project"),
        home: Some(WirePath::from("/home/user/project")),
        title: "zsh".into(),
        cols: 120,
        rows: 40,
        lifecycle: Lifecycle::Exited { code: 3 },
        foreground: Some("claude".into()),
        agent: Some(AgentInfo { name: "claude".into(), state: AgentState::Waiting, what: Some("permission".into()), seen: false }),
        elsewhere: None,
        branch: Some("main".into()),
        history_lost: false,
        attached: true,
        bytes: 4096,
    }
}

fn round_trip<T>(value: &T) -> Vec<T>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    BOTH.iter().map(|e| e.decode(&e.encode(value).unwrap()).unwrap()).collect()
}

#[test]
fn both_encodings_carry_the_same_values() {
    let message = ServerMessage::Reply(Reply {
        id: 7,
        result: CallResult::Sessions { sessions: vec![session()], map: MapSnapshot::default() },
    });
    for back in round_trip(&message) {
        let ServerMessage::Reply(Reply { id: 7, result: CallResult::Sessions { sessions, .. } }) = back else {
            panic!("shape changed")
        };
        assert_eq!(sessions, vec![session()]);
    }
}

#[test]
fn a_call_from_a_newer_peer_decodes_as_unknown_and_keeps_its_id() {
    let text = json!({"t": "request", "id": 41, "call": {"call": "teleport", "where": "mars"}});
    for encoding in BOTH {
        let bytes = encoding.encode(&text).unwrap();
        let ClientMessage::Request(request) = encoding.decode::<ClientMessage>(&bytes).unwrap() else {
            panic!("not a request")
        };
        assert_eq!(request.id, 41, "the daemon can still answer unsupported to the right caller");
        assert!(matches!(request.call, Call::Unknown));
    }
}

#[test]
fn a_message_kind_from_a_newer_peer_is_ignored_rather_than_fatal() {
    let text = json!({"t": "telepathy", "thought": "hello"});
    for encoding in BOTH {
        let bytes = encoding.encode(&text).unwrap();
        assert!(matches!(encoding.decode::<ClientMessage>(&bytes).unwrap(), ClientMessage::Unknown));
        assert!(matches!(encoding.decode::<ServerMessage>(&bytes).unwrap(), ServerMessage::Unknown));
    }
    let update = json!({"t": "update", "update": "weather", "rain": true});
    for encoding in BOTH {
        let bytes = encoding.encode(&update).unwrap();
        assert!(matches!(
            encoding.decode::<ServerMessage>(&bytes).unwrap(),
            ServerMessage::Update(Update::Unknown)
        ));
    }
}

/// PR6: `Unknown` is for kinds nobody has heard of. A known call with a body
/// of the wrong shape is an error, and must not slip through as "unknown".
#[test]
fn a_known_call_with_a_malformed_body_is_an_error_not_unknown() {
    let text = json!({"t": "request", "id": 1, "call": {"call": "resize", "session": "seven", "cols": 80, "rows": 24}});
    for encoding in BOTH {
        let bytes = encoding.encode(&text).unwrap();
        assert!(encoding.decode::<ClientMessage>(&bytes).is_err());
    }
}

#[test]
fn added_and_missing_fields_both_survive() {
    let text = json!({
        "t": "hello", "protocol": 1, "daemon_version": "0.1.0", "run": "r1",
        "capabilities": ["session.spawn"], "from_the_future": {"x": 1}
    });
    for encoding in BOTH {
        let bytes = encoding.encode(&text).unwrap();
        let ServerMessage::Hello(hello) = encoding.decode::<ServerMessage>(&bytes).unwrap() else { panic!() };
        assert_eq!(hello.run, "r1");
        assert_eq!(hello.uptime_secs, 0, "absent field took its default");
    }
}

#[test]
fn every_error_code_round_trips_and_a_future_one_reads_as_unknown() {
    let codes = [
        ErrorCode::NoSuchSession,
        ErrorCode::StaleIncarnation,
        ErrorCode::Stale,
        ErrorCode::Conflict,
        ErrorCode::Missing,
        ErrorCode::TooLarge,
        ErrorCode::Unsupported,
        ErrorCode::Refused,
        ErrorCode::Failed,
        ErrorCode::Unknown,
    ];
    for code in codes {
        let error = CallError::mismatch(code, "a", "b").with_message("diagnostic");
        for back in round_trip(&error) {
            assert_eq!(back, error);
        }
    }
    let future = json!({"code": "quantum_decoherence"});
    for encoding in BOTH {
        let bytes = encoding.encode(&future).unwrap();
        let error: CallError = encoding.decode(&bytes).unwrap();
        assert_eq!(error.code, ErrorCode::Unknown, "never read as success or as retryable");
    }
    let refused = CallError::refused(RefusedReason::QueueFull);
    assert_eq!(serde_json::to_value(&refused).unwrap(), json!({"code": "refused", "details": {"reason": "queue_full"}}));
}

#[test]
fn input_is_positional_and_a_paste_stays_a_byte_string() {
    let paste = ClientMessage::Input { input: Input(9, SessionId(5), 2, InputEvent::Paste { data: vec![b'l', b's', b'\n'] }) };
    let packed = Encoding::MessagePack.encode(&paste).unwrap();
    assert!(packed.windows(3).any(|w| w == b"ls\n"), "bytes, not an array of numbers");
    for back in round_trip(&paste) {
        let ClientMessage::Input { input } = back else { panic!() };
        assert_eq!((input.input_id(), input.session(), input.incarnation()), (9, SessionId(5), 2));
        assert_eq!(input.event(), &InputEvent::Paste { data: b"ls\n".to_vec() });
    }

    let key = Input(1, SessionId(5), 1, InputEvent::Key(KeyInput {
        key: "c".into(), mods: mods::CTRL, text: None, action: KeyAction::Release,
    }));
    for back in round_trip(&key) {
        assert_eq!(back, key);
    }
    let value = serde_json::to_value(&key).unwrap();
    assert!(value.is_array(), "the envelope is a tuple: {value}");

    // A kind of input a newer window invented is dropped, not fatal.
    let future = json!([2, 5, 1, {"k": "gesture", "fingers": 3}]);
    for encoding in BOTH {
        let bytes = encoding.encode(&future).unwrap();
        let input: Input = encoding.decode(&bytes).unwrap();
        assert_eq!(input.event(), &InputEvent::Unknown);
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
        scroll: 0,
        rows: vec![Row(0, vec![
            Span::plain("plain "),
            Span("link".into(), Some(0xff0000), None, attrs::BOLD | attrs::UNDERLINE, Some("https://example.com".into())),
        ])],
        cursor: Some(vec![3, 0]),
        fg: Some(0xc0c0c0),
        bg: Some(0),
        scrollback: Some(Scrollbar { total: 100, offset: 76, len: 24 }),
        history_revision: Some(7),
    };
    for back in round_trip(&delta) {
        assert_eq!(back, delta);
    }
}

#[test]
fn links_reach_only_a_client_that_asked_for_them() {
    let screen = Screen {
        rows: vec![vec![Span("x".into(), None, None, 0, Some("https://example.com".into()))]],
        ..Default::default()
    };
    let without = ScreenTracker::new(true).delta(SessionId(1), 1, &screen).unwrap();
    assert_eq!(without.rows[0].1[0].link(), None);
    let with = ScreenTracker::new(true).with_links(true).delta(SessionId(1), 1, &screen).unwrap();
    assert_eq!(with.rows[0].1[0].link(), Some("https://example.com"));
}

#[test]
fn git_and_document_updates_round_trip() {
    let status = Update::GitStatus(GitStatusInfo {
        root: WirePath::from("/repo"),
        identity: "abc".into(),
        revision: 4,
        freshness: Freshness::Stale,
        observation: Observation::Polling { reason: "coverage_lost".into() },
        branch: Some("main".into()),
        head: None,
        detached: false,
        index_version: "deadbeef".into(),
        in_progress: None,
        entries: vec![GitEntry {
            path: WirePath::from(":(glob)*.txt"),
            orig_path: Some(WirePath::from("-old name\n.txt")),
            index: GitChange::Renamed,
            worktree: GitChange::Modified,
            conflicted: false,
        }],
        error: None,
    });
    let document = Update::Document(DocumentState {
        mutation: None,
        document: 12,
        revision: 3,
        status: DocumentStatus::TooLarge,
        error: Some(CallError::new(ErrorCode::TooLarge)),
        language: Some("rust".into()),
        size: 10,
        observation: Observation::Native,
        body: Some(DocumentBody::Diff {
            old: DiffSideBody { label: DiffSideLabel::Index, version: "1".into(), absent: false, binary: false, size: 3, text: Some(TextBody { text: "a\n".into(), encoding: "utf-8".into(), kinds: vec!["keyword".into()], highlights: vec![Highlight(0, 1, 0)] }) },
            new: DiffSideBody { label: DiffSideLabel::Worktree, version: "2".into(), absent: true, binary: false, size: 0, text: None },
            ops: vec![DiffOp(1, 0, 1, 0, 0)],
        }),
    });
    for update in [status, document] {
        let message = ServerMessage::Update(update);
        for encoding in BOTH {
            let bytes = encoding.encode(&message).unwrap();
            let back: ServerMessage = encoding.decode(&bytes).unwrap();
            assert_eq!(serde_json::to_value(&back).unwrap(), serde_json::to_value(&message).unwrap());
        }
    }
    assert_eq!(serde_json::to_value(DocumentStatus::TooLarge).unwrap(), json!("too-large"));
}

#[test]
fn the_schema_is_printable_from_the_types() {
    let mut generator = schemars::SchemaGenerator::default();
    let client = generator.root_schema_for::<ClientMessage>().to_value();
    let server = generator.root_schema_for::<ServerMessage>().to_value();
    assert!(client.to_string().contains("git_commit"));
    assert!(server.to_string().contains("input_rejected"));
}
