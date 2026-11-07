//! Files sent into sessions (D315): a client hands the daemon a file in
//! pieces, the daemon keeps it in its files folder, and the path it
//! answered with is the file once the end is answered.

mod common;

use std::{path::PathBuf, time::Duration};

use common::*;
use molf_proto::*;
use serde_json::json;

const PIECE: usize = 256 * 1024;

fn begin(peer: &Peer, name: &str, size: usize) -> (u64, PathBuf) {
    match peer.call(Call::FileBegin { name: name.into(), size: size as u64 }) {
        CallResult::FileBegun { file, path } => (file, path.into()),
        other => panic!("begin: {other:?}"),
    }
}

/// `bytes` whole, the way a client sends them: piece after piece.
fn send(peer: &Peer, name: &str, bytes: &[u8]) -> PathBuf {
    let (file, path) = begin(peer, name, bytes.len());
    for (n, data) in bytes.chunks(PIECE).enumerate() {
        peer.ok(Call::FileChunk { file, offset: (n * PIECE) as u64, data: data.to_vec() });
    }
    peer.ok(Call::FileEnd { file });
    path
}

fn listed(daemon: &Daemon) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(daemon.dirs.files_dir())
        .map(|entries| entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn a_file_arrives_whole_under_the_path_promised() {
    let daemon = start();
    let peer = connect_afar(&daemon);
    let bytes: Vec<u8> = (0..PIECE * 3 + 17).map(|i| (i % 251) as u8).collect();
    let path = send(&peer, "Screenshot 2026-11-07 at 10.12.png", &bytes);
    assert_eq!(path, daemon.dirs.files_dir().join("Screenshot-2026-11-07-at-10.12.png"));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(listed(&daemon), ["Screenshot-2026-11-07-at-10.12.png"], "no part file is left");

    let again = send(&peer, "Screenshot 2026-11-07 at 10.12.png", b"x");
    assert_eq!(again.file_name().unwrap(), "Screenshot-2026-11-07-at-10.12-2.png", "a name taken is not overwritten");
}

#[test]
fn a_file_that_does_not_arrive_whole_leaves_nothing() {
    let daemon = start();
    let peer = connect(&daemon);

    let (file, _) = begin(&peer, "shot.png", 10);
    peer.ok(Call::FileChunk { file, offset: 0, data: vec![1; 4] });
    assert_eq!(peer.error(Call::FileEnd { file }).code, ErrorCode::Failed, "four of ten bytes");
    assert_eq!(listed(&daemon), Vec::<String>::new());

    let (file, _) = begin(&peer, "shot.png", 10);
    peer.ok(Call::FileChunk { file, offset: 0, data: vec![1; 4] });
    peer.ok(Call::FileCancel { file });
    assert_eq!(listed(&daemon), Vec::<String>::new(), "a cancel");
    assert_eq!(peer.error(Call::FileChunk { file, offset: 4, data: vec![1] }).code, ErrorCode::Failed);

    let (file, _) = begin(&peer, "shot.png", 10);
    let error = peer.error(Call::FileChunk { file, offset: 2, data: vec![1; 4] });
    assert_eq!(error.code, ErrorCode::Failed, "a piece out of place");
    assert_eq!(listed(&daemon), Vec::<String>::new(), "ends the upload");

    let (file, _) = begin(&peer, "shot.png", 10);
    peer.ok(Call::FileChunk { file, offset: 0, data: vec![1; 4] });
    assert_eq!(listed(&daemon), [".shot.png.part", "shot.png"]);
    drop(peer);
    let deadline = std::time::Instant::now() + WAIT;
    while !listed(&daemon).is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(listed(&daemon), Vec::<String>::new(), "the connection ended");
}

#[test]
fn a_host_that_takes_no_files_says_so() {
    let daemon = start();
    let peer = connect(&daemon);
    let CallResult::State(state) = peer.call(Call::Subscribe) else { panic!("no state") };
    assert!(state.files, "files are taken unless daemon.json says otherwise");

    peer.ok(Call::EditDaemonSettings {
        edits: vec![SettingEdit { path: vec!["files".into()], value: Some(json!(false)) }],
    });
    let told = peer.wait_for(|u| match u {
        Update::StateChanged(StateChange { files: Some(files), .. }) => Some(*files),
        _ => None,
    });
    assert_eq!(told, Some(false), "every subscriber hears of it");
    let error = peer.error(Call::FileBegin { name: "shot.png".into(), size: 1 });
    assert_eq!(error.reason(), Some(RefusedReason::FilesDisabled));
    assert_eq!(listed(&daemon), Vec::<String>::new());
}

#[test]
fn files_older_than_a_week_go_when_the_daemon_starts() {
    let temp = temp_dir("molf-t");
    let files = dirs_in(temp.path()).files_dir();
    std::fs::create_dir_all(&files).unwrap();
    let old = files.join("old.png");
    let new = files.join("new.png");
    std::fs::write(&old, b"x").unwrap();
    std::fs::write(&new, b"x").unwrap();
    let eight_days = std::time::SystemTime::now() - Duration::from_secs(8 * 24 * 60 * 60);
    std::fs::File::options().write(true).open(&old).unwrap().set_modified(eight_days).unwrap();
    let daemon = start_in(temp);
    assert!(!old.exists(), "eight days old");
    assert!(new.exists());
    drop(daemon);
}
