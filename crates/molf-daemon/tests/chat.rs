//! The chat view end to end (D200): the plugin's requests over the chat
//! socket, as Claude Code's plugin makes them, and a window's calls.

mod common;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    time::{Duration, Instant},
};

use common::*;
use molf_agents::{HookEvent, Signal};
use molf_proto::{Call, CallResult, ChatItem, ErrorCode, SessionInfo, Update};
use serde_json::{Value, json};

/// The run's pid is the test's own: the daemon watches it, and a run whose
/// process is gone is over before the test begins.
fn run() -> String {
    format!("{}-chat", std::process::id())
}

/// One request of the plugin's; the answer's body.
fn post(daemon: &Daemon, session: &SessionInfo, route: &str, body: Value) -> String {
    let mut body = body;
    body["session"] = json!(session.id.0);
    body["incarnation"] = json!(session.incarnation);
    body["run"] = json!(run());
    let body = body.to_string();
    let mut stream = UnixStream::connect(daemon.dirs.chat_socket()).unwrap();
    write!(stream, "POST /{route} HTTP/1.1\r\nHost: molf\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer.split_once("\r\n\r\n").unwrap().1.to_string()
}

/// A session whose agent run is `RUN`, as the hooks would have said.
fn agent_session(daemon: &Daemon, peer: &Peer) -> SessionInfo {
    let session = peer.spawn(Path::new("/tmp"));
    daemon.hub.agent_event(HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        agent: molf_agents::Agent::Claude,
        run: run(),
        signal: Signal::Started,
    });
    session
}

fn chat_items(peer: &Peer) -> Option<(bool, u64, Vec<ChatItem>)> {
    peer.wait_for(|update| match update {
        Update::Chat { reset, first, items, .. } => Some((*reset, *first, items.clone())),
        _ => None,
    })
}

#[test]
fn a_window_sees_the_conversation_and_what_is_added_to_it() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = agent_session(&daemon, &peer);
    post(
        &daemon,
        &session,
        "start",
        json!({ "model": "claude-haiku", "items": [{ "kind": "user", "text": "earlier" }] }),
    );
    let chat = || daemon.hub.sessions().into_iter().find(|s| s.id == session.id).unwrap().agent.unwrap().chat;
    assert!(until(chat), "the list says the session can be shown as a chat");

    peer.ok(Call::ChatAttach { session: session.id });
    assert_eq!(chat_items(&peer), Some((true, 0, vec![ChatItem::User { text: "earlier".into() }])));
    post(
        &daemon,
        &session,
        "items",
        json!({ "items": [{ "kind": "tool", "id": "t1", "name": "Bash", "input": { "command": "ls -la" } }] }),
    );
    let tool = ChatItem::Tool { id: "t1".into(), name: "Bash".into(), summary: "ls -la".into() };
    assert_eq!(chat_items(&peer), Some((false, 1, vec![tool])));
    peer.ok(Call::Shutdown);
}

#[test]
fn a_permission_waits_for_the_window_and_goes_to_the_terminal_without_one() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = agent_session(&daemon, &peer);
    post(&daemon, &session, "start", json!({}));
    let ask = json!({ "id": "t9", "tool": "Bash", "input": { "command": "rm -rf target" } });

    // Nobody shows the chat: the terminal asks, at once.
    let started = Instant::now();
    assert_eq!(post(&daemon, &session, "ask", ask.clone()), "ask");
    assert!(started.elapsed() < Duration::from_secs(1));

    peer.ok(Call::ChatAttach { session: session.id });
    let answered = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| post(&daemon, &session, "ask", ask.clone()));
        let shown = peer.wait_for(|update| match update {
            Update::Chat { live, .. } => live.ask.as_ref().map(|ask| ask.summary.clone()),
            _ => None,
        });
        assert_eq!(shown.as_deref(), Some("rm -rf target"));
        // The list says the agent waits, as its hook would have.
        let state = || daemon.hub.sessions().into_iter().find(|s| s.id == session.id).unwrap().agent.unwrap().state;
        assert!(until(|| state() == molf_proto::AgentState::Waiting));
        peer.ok(Call::ChatAnswer { session: session.id, ask: "t9".into(), allow: true });
        waiting.join().unwrap()
    });
    assert_eq!(answered, "allow");
    let state = daemon.hub.sessions().into_iter().find(|s| s.id == session.id).unwrap().agent.unwrap().state;
    assert_eq!(state, molf_proto::AgentState::Working, "answered is working again");
    // Answered once; a second answer is to a question nobody asks any more.
    let error = peer.error(Call::ChatAnswer { session: session.id, ask: "t9".into(), allow: false });
    assert_eq!(error.code, ErrorCode::Stale);

    // The window stops showing the chat while the agent waits: back to the
    // terminal.
    let released = std::thread::scope(|scope| {
        let waiting =
            scope.spawn(|| post(&daemon, &session, "ask", json!({ "id": "t10", "tool": "Bash", "input": {} })));
        peer.wait_for(|update| match update {
            Update::Chat { live, .. } => live.ask.as_ref().filter(|ask| ask.id == "t10").map(|_| ()),
            _ => None,
        });
        peer.ok(Call::ChatDetach { session: session.id });
        waiting.join().unwrap()
    });
    assert_eq!(released, "ask");
    peer.ok(Call::Shutdown);
}

#[test]
fn a_message_from_the_window_is_the_plugins_next_order() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = agent_session(&daemon, &peer);
    // Nobody to take it before the plugin reports.
    let error = peer.error(Call::ChatSend { session: session.id, text: "hello".into() });
    assert_eq!(error.code, ErrorCode::Failed);

    post(&daemon, &session, "start", json!({}));
    let order = std::thread::scope(|scope| {
        let polling = scope.spawn(|| post(&daemon, &session, "poll", json!({})));
        std::thread::sleep(Duration::from_millis(200));
        peer.ok(Call::ChatSend { session: session.id, text: "fix the tests".into() });
        polling.join().unwrap()
    });
    assert_eq!(serde_json::from_str::<Value>(&order).unwrap(), json!({ "kind": "prompt", "text": "fix the tests" }));

    peer.ok(Call::ChatCommand {
        session: session.id,
        command: molf_proto::ChatCommand::Model { name: "haiku".into() },
    });
    assert_eq!(
        serde_json::from_str::<Value>(&post(&daemon, &session, "poll", json!({}))).unwrap(),
        json!({ "kind": "command", "command": "model", "args": "haiku" })
    );
    // A model is a word: anything that could ride along into the prompt is refused.
    let CallResult::Error(error) = peer.call(Call::ChatCommand {
        session: session.id,
        command: molf_proto::ChatCommand::Model { name: "haiku\nrm -rf /".into() },
    }) else {
        panic!("a model name with a newline in it was taken");
    };
    assert_eq!(error.code, ErrorCode::Unsupported);
    peer.ok(Call::Shutdown);
}

#[test]
fn the_commands_reach_a_window_once_and_again_when_they_change() {
    let daemon = start();
    let peer = connect(&daemon);
    let session = agent_session(&daemon, &peer);
    post(&daemon, &session, "start", json!({}));
    post(&daemon, &session, "commands", json!({ "commands": [{ "name": "compact", "description": "Compact" }] }));
    let commands = |peer: &Peer| {
        peer.wait_for(|update| match update {
            Update::Chat { commands, .. } => Some(commands.clone()),
            _ => None,
        })
    };
    peer.ok(Call::ChatAttach { session: session.id });
    let first = commands(&peer).flatten().expect("the list with the conversation");
    assert_eq!(first.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["compact"]);

    post(&daemon, &session, "items", json!({ "items": [{ "kind": "user", "text": "hi" }] }));
    assert_eq!(commands(&peer), Some(None), "an unchanged list is not sent again");

    post(&daemon, &session, "commands", json!({ "commands": [{ "name": "compact" }, { "name": "review" }] }));
    let changed = commands(&peer).flatten().expect("a changed list");
    assert_eq!(changed.len(), 2);
    peer.ok(Call::Shutdown);
}
