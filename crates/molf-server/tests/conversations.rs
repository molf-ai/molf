//! Past conversations deleted for good, and put back (D444): a daemon whose
//! home has two Claude Code accounts, transcripts written by the test, and
//! agents that are only their hooks — no Claude Code runs.

#![cfg(unix)]

mod common;

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use common::{claude::*, *};
use molf_agents::{Agent, HookEvent, Signal};
use molf_proto::*;

/// Claude Code's spelling of a folder as a directory name.
fn spelled(folder: &Path) -> String {
    folder.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// A transcript of conversation `id` that ran in `folder`, under the
/// configuration directory `config` of `home`.
fn transcript(home: &Path, config: &str, folder: &Path, id: &str) -> PathBuf {
    // The folder is there: the list leaves out a gone folder's (D446).
    std::fs::create_dir_all(folder).unwrap();
    let dir = home.join(config).join("projects").join(spelled(folder));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{id}.jsonl"));
    let line = serde_json::json!({ "type": "user", "cwd": folder,
        "message": { "role": "user", "content": format!("talk {id}") } });
    std::fs::write(&path, format!("{line}\n")).unwrap();
    path
}

/// The ids the daemon lists under `folder`, sorted.
fn listed(peer: &Peer, folder: &Path) -> Vec<String> {
    match peer.call(Call::Conversations { folders: vec![WirePath::new(folder)], limit: 8 }) {
        CallResult::Conversations { conversations } => {
            let mut ids: Vec<String> = conversations.into_iter().map(|c| c.id).collect();
            ids.sort();
            ids
        }
        other => panic!("{other:?}"),
    }
}

fn delete(peer: &Peer, id: &str, config_dir: Option<PathBuf>) -> CallResult {
    let conversation =
        WhichConversation::Listed { agent: "claude".into(), id: id.into(), config_dir: config_dir.map(WirePath::new) };
    peer.call(Call::DeleteConversation { conversation })
}

/// An agent in `session`, as its hooks would say: started, and in
/// conversation `id` of `transcript`. Its run names no pid.
fn agent_in(daemon: &Daemon, session: &SessionInfo, id: &str, transcript: &Path) {
    for signal in [Signal::Started, Signal::Conversation { id: id.into(), transcript: transcript.to_path_buf() }] {
        daemon.hub.agent_event(HookEvent {
            session: session.id.0,
            incarnation: session.incarnation,
            agent: Agent::Claude,
            run: format!("run-{id}"),
            signal,
        });
    }
}

/// D444: a delete moves exactly that conversation — its transcript and the
/// folder of its id, and the copy a move to the other account left there
/// (D295) — into the daemon's trash, and it is out of the list rather than
/// shown from the other account; the Undo puts it back, and it is listed
/// again. Another account's own is named by the directory the list gave.
#[test]
fn a_deleted_conversation_leaves_the_list_until_the_undo() {
    let (daemon, home) = start_at_home();
    let peer = connect(&daemon);
    let folder = home.join("work/app");
    let one = transcript(&home, ".claude", &folder, "c-one");
    std::fs::create_dir_all(one.with_extension("").join("subagents")).unwrap();
    std::fs::write(one.with_extension("").join("subagents/agent-a.jsonl"), "side\n").unwrap();
    let moved = transcript(&home, ".claude-secondary", &folder, "c-one");
    let two = transcript(&home, ".claude", &folder, "c-two");
    let three = transcript(&home, ".claude-secondary", &folder, "c-three");
    assert_eq!(listed(&peer, &folder), ["c-one", "c-three", "c-two"]);

    let CallResult::ConversationDeleted(deleted) = delete(&peer, "c-one", None) else { panic!("not deleted") };
    assert_eq!(deleted.id, "c-one");
    let entry = daemon.dirs.state.join("trash/conversations").join(&deleted.trashed);
    assert!(entry.join("0-c-one.jsonl").is_file(), "the transcript is in the trash");
    assert!(entry.join("1-c-one/subagents/agent-a.jsonl").is_file(), "with the folder of its id");
    assert!(entry.join("2-c-one.jsonl").is_file(), "and the other account's copy");
    assert!(!one.exists() && !one.with_extension("").exists() && !moved.exists());
    assert!(two.is_file() && three.is_file(), "nothing else moved");
    assert_eq!(listed(&peer, &folder), ["c-three", "c-two"], "out of the list, from either account");

    peer.ok(Call::RestoreConversation { trashed: deleted.trashed.clone() });
    assert!(one.is_file() && one.with_extension("").join("subagents/agent-a.jsonl").is_file() && moved.is_file());
    assert!(!entry.exists());
    assert_eq!(listed(&peer, &folder), ["c-one", "c-three", "c-two"], "back in the list");
    let again = peer.call(Call::RestoreConversation { trashed: deleted.trashed });
    assert!(matches!(again, CallResult::ConversationRefused(ConversationFailure::NotFound)), "{again:?}");

    let secondary = home.join(".claude-secondary");
    let deleted = delete(&peer, "c-three", Some(secondary));
    assert!(matches!(deleted, CallResult::ConversationDeleted(_)), "{deleted:?}");
    assert!(!three.exists());
    assert_eq!(listed(&peer, &folder), ["c-one", "c-two"]);
}

/// D444: nothing outside the agent's folders is touched — an id that walks
/// out, a directory the daemon does not list conversations from, a trash
/// name that is a path — and a conversation a session's agent is in now is
/// refused.
#[test]
fn nothing_outside_and_nothing_running_is_deleted() {
    let (daemon, home) = start_at_home();
    let peer = connect(&daemon);
    let folder = home.join("work/app");
    let busy = transcript(&home, ".claude", &folder, "c-busy");
    let notes = home.join("notes/c-busy.jsonl");
    std::fs::create_dir_all(notes.parent().unwrap()).unwrap();
    std::fs::write(&notes, "mine\n").unwrap();
    let refused = |result: CallResult| match result {
        CallResult::ConversationRefused(why) => why,
        other => panic!("{other:?}"),
    };
    for id in ["../../notes/c-busy", "c-busy/..", "", "c-busy.jsonl"] {
        assert_eq!(refused(delete(&peer, id, None)), ConversationFailure::Outside, "{id:?}");
    }
    assert_eq!(refused(delete(&peer, "c-busy", Some(home.join("notes")))), ConversationFailure::Outside);
    for trashed in ["../../notes", "/etc", "1-c/../x"] {
        let result = peer.call(Call::RestoreConversation { trashed: trashed.into() });
        assert_eq!(refused(result), ConversationFailure::Outside, "{trashed:?}");
    }
    assert!(notes.is_file() && busy.is_file());

    let session = peer.spawn_program(&tmp(), Some(sh()), &[]);
    agent_in(&daemon, &session, "c-busy", &busy);
    assert_eq!(refused(delete(&peer, "c-busy", None)), ConversationFailure::Running);
    assert!(busy.is_file(), "left under its agent");
    assert_eq!(refused(delete(&peer, "c-gone", None)), ConversationFailure::NotFound);
}

/// D444: "Stop and delete" names the session, not the conversation — only
/// the daemon knows which one its agent is in: the session stops, and once
/// it has gone its conversation is in the trash. A session whose agent is
/// in none the daemon knows stops all the same, and says so.
#[test]
fn stop_and_delete_stops_the_session_then_deletes_its_conversation() {
    let (daemon, home) = start_at_home();
    let peer = connect(&daemon);
    let folder = home.join("work/app");
    let running = transcript(&home, ".claude", &folder, "c-run");
    let session = peer.spawn_program(&tmp(), Some(sh()), &[]);
    agent_in(&daemon, &session, "c-run", &running);
    assert_eq!(listed(&peer, &folder), ["c-run"]);

    let call = WhichConversation::Session { session: session.id, incarnation: session.incarnation };
    let result = peer.call(Call::DeleteConversation { conversation: call });
    let CallResult::ConversationDeleted(deleted) = result else { panic!("{result:?}") };
    assert_eq!(deleted.id, "c-run");
    assert!(!daemon.hub.has_session(session.id), "stopped");
    assert!(!running.exists(), "and its conversation deleted");
    assert!(listed(&peer, &folder).is_empty());

    let plain = peer.spawn_program(&tmp(), Some(sh()), &[]);
    let call = WhichConversation::Session { session: plain.id, incarnation: plain.incarnation };
    let result = peer.call(Call::DeleteConversation { conversation: call });
    assert!(matches!(result, CallResult::ConversationRefused(ConversationFailure::NoConversation)), "{result:?}");
    assert!(!daemon.hub.has_session(plain.id), "stopped all the same");
}

/// D444: what lay in the trash more than thirty days is emptied when the
/// daemon starts; what is younger stays.
#[test]
fn old_deleted_conversations_are_emptied_when_the_daemon_starts() {
    let temp = temp_dir("molf-a");
    let trash = temp.path().join("state/trash/conversations");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let (old, young) = (trash.join("1000-c-old"), trash.join(format!("{}-c-young", now - 24 * 60 * 60)));
    for entry in [&old, &young] {
        std::fs::create_dir_all(entry).unwrap();
        std::fs::write(entry.join("c.jsonl"), "x\n").unwrap();
    }
    let (_daemon, _home) = start_at_home_in(temp);
    let deadline = Instant::now() + WAIT;
    while old.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!old.exists(), "emptied");
    assert!(young.join("c.jsonl").is_file(), "a day old stays");
}
