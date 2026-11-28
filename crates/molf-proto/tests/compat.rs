//! The wire contract, in both encodings (PR2, PR6, PR8, PR12; TS6).

use molf_proto::{activity::Kind, *};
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
            name: "claude-code".into(),
            state: AgentState::Waiting,
            need: Some(AgentNeed::Permission),
            message: Some("Allow Bash(cargo test)?".into()),
            seen: false,
        }),
        notice: None,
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
fn the_daemon_state_and_its_changes_round_trip_and_a_condition_nobody_knows_is_an_error() {
    let listen = |listen: &str, detail: &str| Condition {
        kind: ConditionKind::NetListen { listen: listen.into(), detail: detail.into() },
        need: Kind::Action,
        about: Some(About { key: vec!["net".into(), "listen".into(), listen.into()], place: None }),
        remedies: vec![Remedy::ShowSetting],
    };
    let unknown = Condition {
        kind: ConditionKind::Config { problem: ConfigProblem::UnknownKey { key: "tery".into(), near: None } },
        need: Kind::Action,
        about: Some(About { key: vec!["tery".into()], place: Some(FilePlace { line: 4, column: 3 }) }),
        remedies: vec![Remedy::OpenFile, Remedy::ShowSetting],
    };
    let problems = vec![listen("*:7600", "a wildcard"), listen("wlan0:7600", "port taken"), unknown];
    let state = DaemonState {
        sessions: vec![session()],
        conditions: problems.clone(),
        voice: true,
        name: "studio".into(),
        extra_keys: Some(vec![vec![ExtraKey { key: "ESC".into(), popup: None }]]),
    };
    let message = ServerMessage::Reply(Reply { id: 3, result: CallResult::State(state.clone()) });
    for back in round_trip(&message) {
        let ServerMessage::Reply(Reply { id: 3, result: CallResult::State(back) }) = back else {
            panic!("shape changed")
        };
        assert_eq!(back, state);
    }
    // A part left out is a part unchanged, in both encodings: not a default.
    let change = StateChange { conditions: Some(problems), name: Some("studio".into()), ..Default::default() };
    let update = ServerMessage::Update(Update::StateChanged(change.clone()));
    for back in round_trip(&update) {
        let ServerMessage::Update(Update::StateChanged(back)) = back else { panic!("shape changed") };
        assert_eq!(back, change);
        assert_eq!((back.voice, back.extra_keys), (None, None));
    }
    let future = json!({"t": "update", "body": {"update": "state_changed", "body": {"conditions": [{"kind": {"kind": "disk_on_fire", "how": "badly"}, "need": "action"}]}}});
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
        marks: Some(vec![
            Mark(75, MarkKind::Restored { written: Some(1_793_378_520) }),
            Mark(76, MarkKind::Restored { written: None }),
        ]),
        images: Some(vec![Placement {
            image: u64::MAX,
            row: -2,
            col: -1,
            cols: 12,
            rows: 6,
            offset: (3, 5),
            size: (117, 115),
            source: (0, 0, 640, 480),
            z: i32::MIN,
            cell: CellPixels(10, 20),
        }]),
    };
    for back in round_trip(&delta) {
        assert_eq!(back, delta);
    }
}

/// The cell of a showing (D363): two numbers when the client draws, absent
/// when it does not — and absent is what a client that never heard of it
/// sends.
#[test]
fn a_showing_names_its_cell_or_leaves_it_out() {
    let attach = |cell| Call::Attach {
        session: SessionId(1),
        cols: 80,
        rows: 24,
        interval_ms: None,
        observer: false,
        overscan: 0,
        cell,
    };
    let said = serde_json::to_value(attach(Some(CellPixels(9, 19)))).unwrap();
    assert_eq!(said["cell"], json!([9, 19]));
    assert!(serde_json::to_value(attach(None)).unwrap().get("cell").is_none());
    for back in round_trip(&attach(Some(CellPixels(9, 19)))) {
        let Call::Attach { cell, .. } = back else { panic!("shape changed") };
        assert_eq!(cell, Some(CellPixels(9, 19)));
    }
    let resize: Call =
        serde_json::from_value(json!({ "call": "resize", "session": 1, "cols": 80, "rows": 24 })).unwrap();
    let Call::Resize { cell: None, .. } = resize else { panic!("no cell said is no cell") };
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
        marks: None,
        images: None,
    };
    for back in round_trip(&delta) {
        assert_eq!(back.rows[0].1[0].link.as_deref(), Some("https://example.com"));
    }
}
