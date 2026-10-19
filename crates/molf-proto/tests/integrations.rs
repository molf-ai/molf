//! Integrations on the wire (D400): every new call, answer and part of the
//! state in both encodings, and the token nowhere it should not be.

use molf_proto::*;
use serde_json::json;

const BOTH: [Encoding; 2] = [Encoding::Json, Encoding::MessagePack];

/// A fake token: no test holds a real one.
const TOKEN: &str = "pds_test_x";

fn round_trip<T>(value: &T) -> Vec<T>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    BOTH.iter().map(|e| e.decode(&e.encode(value).unwrap()).unwrap()).collect()
}

fn connected() -> IntegrationInfo {
    IntegrationInfo {
        id: PASTEDEV.into(),
        connected: true,
        account: Some("fleffy".into()),
        base_url: Some("https://paste.dev.su".into()),
        unverified: false,
        problem: Some(IntegrationFailure::Refused {
            status: 401,
            code: Some("unauthorized".into()),
            message: Some("invalid api key".into()),
        }),
    }
}

fn calls() -> Vec<Call> {
    vec![
        Call::ListIntegrations,
        Call::ConnectIntegration { id: PASTEDEV.into(), token: Secret::new(TOKEN), base_url: None },
        Call::ConnectIntegration {
            id: PASTEDEV.into(),
            token: Secret::new(TOKEN),
            base_url: Some("http://127.0.0.1:9".into()),
        },
        Call::DisconnectIntegration { id: PASTEDEV.into() },
        Call::PublishPaste { source: PasteSource::Text { content: "fn main() {}".into() }, name: None, kind: None },
        Call::PublishPaste {
            source: PasteSource::Diff { session: SessionId(7), path: Some("src/a.rs".into()) },
            name: Some("a.diff".into()),
            kind: Some(PasteKind::Code),
        },
        Call::PublishPaste {
            source: PasteSource::Diff { session: SessionId(7), path: None },
            name: None,
            kind: Some(PasteKind::Markdown),
        },
    ]
}

#[test]
fn every_integration_call_round_trips() {
    for call in calls() {
        let message = ClientMessage::Request(Request { id: 4, call: call.clone() });
        for back in round_trip(&message) {
            let ClientMessage::Request(Request { id: 4, call: back }) = back else { panic!("shape changed") };
            assert_eq!(format!("{back:?}"), format!("{call:?}"));
        }
    }
    // The spelling a browser client writes by hand.
    let publish = json!({"t": "request", "id": 1, "call": {
        "call": "publish_paste", "source": {"from": "text", "content": "hi"}, "kind": "markdown"}});
    let message: ClientMessage = serde_json::from_value(publish).unwrap();
    let ClientMessage::Request(Request { call: Call::PublishPaste { source, name, kind }, .. }) = message else {
        panic!()
    };
    assert_eq!(source, PasteSource::Text { content: "hi".into() });
    assert_eq!((name, kind), (None, Some(PasteKind::Markdown)));
}

#[test]
fn the_answers_round_trip() {
    for result in [
        CallResult::Integrations { list: vec![connected()] },
        CallResult::Published { url: "https://paste.dev.su/c/abc".into() },
        CallResult::Error(CallError::integration(IntegrationFailure::TooLarge { limit: 1_048_576 })),
        CallResult::Error(CallError::integration(IntegrationFailure::Unreachable { detail: "refused".into() })),
    ] {
        let message = ServerMessage::Reply(Reply { id: 9, result: result.clone() });
        for back in round_trip(&message) {
            let ServerMessage::Reply(Reply { id: 9, result: back }) = back else { panic!("shape changed") };
            assert_eq!(format!("{back:?}"), format!("{result:?}"));
        }
    }
    let error = CallError::integration(IntegrationFailure::NotConnected);
    assert_eq!(error.integration_failure(), Some(&IntegrationFailure::NotConnected));
    assert_eq!(
        serde_json::to_value(&error).unwrap(),
        json!({"code": "failed", "details": {"integration": {"why": "not_connected"}}})
    );
}

#[test]
fn the_state_carries_the_integrations_and_a_change_of_them() {
    let state = DaemonState { integrations: Some(vec![connected()]), ..Default::default() };
    let message = ServerMessage::Reply(Reply { id: 3, result: CallResult::State(state.clone()) });
    for back in round_trip(&message) {
        let ServerMessage::Reply(Reply { result: CallResult::State(back), .. }) = back else { panic!() };
        assert_eq!(back, state);
    }
    let change = StateChange { integrations: Some(vec![]), ..Default::default() };
    assert!(!change.is_empty());
    for back in round_trip(&ServerMessage::Update(Update::StateChanged(change.clone()))) {
        let ServerMessage::Update(Update::StateChanged(back)) = back else { panic!() };
        assert_eq!(back, change);
    }
    // A daemon that says nothing of them: none, not an error.
    let before = json!({"sessions": [], "problems": [], "voice": false, "name": "h"});
    let state: DaemonState = serde_json::from_value(before).unwrap();
    assert_eq!(state.integrations, None);
}

/// A call that carries a token prints without it, so a `{:?}` in a log
/// cannot leak it; the state a daemon sends has nowhere to put one.
#[test]
fn the_token_is_never_printed_and_never_in_the_state() {
    for call in calls() {
        assert!(!format!("{call:?}").contains(TOKEN), "{call:?}");
        let message = ClientMessage::Request(Request { id: 1, call });
        assert!(!format!("{message:?}").contains(TOKEN));
    }
    let state = DaemonState { integrations: Some(vec![connected()]), ..Default::default() };
    for encoding in BOTH {
        let bytes = encoding.encode(&ServerMessage::Reply(Reply { id: 1, result: CallResult::State(state.clone()) }));
        let bytes = bytes.unwrap();
        assert!(!bytes.windows(TOKEN.len()).any(|window| window == TOKEN.as_bytes()));
    }
}
