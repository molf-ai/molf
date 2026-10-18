//! The git calls of the Changes panel on the wire (D300), in both encodings.

use molf_proto::*;
use serde_json::json;

const BOTH: [Encoding; 2] = [Encoding::Json, Encoding::MessagePack];

fn round_trip<T>(value: &T) -> Vec<T>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    BOTH.iter().map(|e| e.decode(&e.encode(value).unwrap()).unwrap()).collect()
}

fn status() -> GitStatus {
    GitStatus {
        root: WirePath::from("/home/user/project-feature"),
        branch: Some("feature/changes".into()),
        head: Some("1a2b3c4".into()),
        upstream: Some("origin/feature/changes".into()),
        ahead: 2,
        behind: 0,
        remote: true,
        files: vec![
            GitFile {
                path: "src/new name.rs".into(),
                from: Some("src/old.rs".into()),
                staged: Some(GitChange::Renamed),
                unstaged: Some(GitChange::Modified),
                lines: Some((12, 3)),
            },
            GitFile { path: "logo.png".into(), unstaged: Some(GitChange::Modified), ..GitFile::default() },
            GitFile {
                path: "notes.md".into(),
                unstaged: Some(GitChange::Untracked),
                lines: Some((4, 0)),
                ..GitFile::default()
            },
        ],
        truncated: false,
    }
}

#[test]
fn every_git_call_round_trips() {
    let session = SessionId(0x1f_ffff_ffff_ffff);
    let calls = [
        Call::GitStatus { session },
        Call::GitWatch { sessions: vec![session, SessionId(7)], focused: vec![session] },
        Call::GitDiff { session, path: "src/new name.rs".into(), from: Some("src/old.rs".into()) },
        Call::GitDiff { session, path: "a.rs".into(), from: None },
        Call::GitCommit { session, message: "Add the panel\n\n- and its tests".into(), all: true },
        Call::GitPush { session },
        Call::GitPrDraft { session },
        Call::GitPr { session, title: "Changes panel".into(), body: "- one\n- two".into(), draft: true },
        Call::GitSuggest { session },
    ];
    for call in calls {
        let message = ClientMessage::Request(Request { id: 9, call: call.clone() });
        for back in round_trip(&message) {
            let ClientMessage::Request(Request { id: 9, call: back }) = back else { panic!("shape changed") };
            // `Call` has no `PartialEq`: its debug form says the same.
            assert_eq!(format!("{back:?}"), format!("{call:?}"));
        }
    }
}

#[test]
fn every_git_answer_and_update_round_trips() {
    let failure = GitFailure::Command { program: "git".into(), code: Some(1), message: "hook said no".into() };
    let results = [
        CallResult::GitStatus(GitState::Repository(status())),
        CallResult::GitStatus(GitState::NotARepository),
        CallResult::GitStatus(GitState::Failed { failure: GitFailure::TimedOut { seconds: 10 } }),
        CallResult::GitDiff(GitDiff {
            path: "a.rs".into(),
            text: "diff --git a/a.rs b/a.rs\n@@ -1 +1 @@\n-x\n+y\n".into(),
            truncated: true,
            binary: false,
        }),
        CallResult::GitCommitted { commit: "1a2b3c4".into() },
        CallResult::GitPushed { upstream: "origin/feature".into() },
        CallResult::GitPrDraft { title: "Changes panel".into(), body: "- one".into() },
        CallResult::PullRequest { url: "https://github.com/o/r/pull/12".into(), existed: false },
        CallResult::Error(CallError::git(failure.clone())),
    ];
    for result in results {
        let message = ServerMessage::Reply(Reply { id: 3, result: result.clone() });
        for back in round_trip(&message) {
            let ServerMessage::Reply(Reply { id: 3, result: back }) = back else { panic!("shape changed") };
            assert_eq!(format!("{back:?}"), format!("{result:?}"));
        }
    }
    let update =
        ServerMessage::Update(Update::GitStatus { session: SessionId(5), state: GitState::Repository(status()) });
    for back in round_trip(&update) {
        let ServerMessage::Update(Update::GitStatus { session, state }) = back else { panic!("shape changed") };
        assert_eq!(session, SessionId(5));
        assert_eq!(state, GitState::Repository(status()));
    }
    let CallResult::Error(error) = round_trip(&CallResult::Error(CallError::git(failure.clone()))).remove(1) else {
        panic!()
    };
    assert_eq!(error.git_failure(), Some(&failure));
}

/// What a capture shows: the call by its name, the state by its own tag.
#[test]
fn the_json_reads_as_what_it_is() {
    let call = ClientMessage::Request(Request {
        id: 1,
        call: Call::GitCommit { session: SessionId(2), message: "m".into(), all: false },
    });
    assert_eq!(
        serde_json::to_value(&call).unwrap(),
        json!({"t": "request", "id": 1, "call": {"call": "git_commit", "session": 2, "message": "m", "all": false}})
    );
    let state = serde_json::to_value(GitState::NotARepository).unwrap();
    assert_eq!(state, json!({"state": "not_a_repository"}));
    let file = serde_json::to_value(GitFile {
        path: "a".into(),
        unstaged: Some(GitChange::Untracked),
        lines: Some((2, 0)),
        ..GitFile::default()
    })
    .unwrap();
    assert_eq!(file, json!({"path": "a", "unstaged": "untracked", "lines": [2, 0]}));
}

/// A watch from a client that names only `sessions` watches none closely.
#[test]
fn a_watch_without_focus_is_read_as_none_focused() {
    let text = json!({"t": "request", "id": 1, "call": {"call": "git_watch", "sessions": [4]}});
    for encoding in BOTH {
        let bytes = encoding.encode(&text).unwrap();
        let ClientMessage::Request(Request { call: Call::GitWatch { sessions, focused }, .. }) =
            encoding.decode::<ClientMessage>(&bytes).unwrap()
        else {
            panic!()
        };
        assert_eq!((sessions, focused), (vec![SessionId(4)], vec![]));
    }
}
