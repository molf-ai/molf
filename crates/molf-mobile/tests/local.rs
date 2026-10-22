//! The Mac window's core against this computer's daemon over its unix
//! socket: the local host, the window's seat, and the daemon started when
//! nothing answers.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use molf_mobile::{Core, HostState, LOCAL_HOST, Listener, MemoryStorage, SettingsFile};
use molf_platform::Dirs;
use molf_proto::*;

const WAIT: Duration = Duration::from_secs(15);

fn until(mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[derive(Default)]
struct Quiet(Mutex<Vec<u64>>);

impl Listener for Quiet {
    fn hosts_changed(&self) {}
    fn sessions_changed(&self, _host: String) {}
    fn screen_changed(&self, _host: String, session: u64) {
        self.0.lock().unwrap().push(session);
    }
    fn settings_changed(&self, _host: String) {}
    fn notice(&self, _host: String, _code: String) {}
    fn attention(&self, _host: String, _session: u64, _name: String, _state: molf_mobile::AgentDot) {}
    fn attention_gone(&self, _host: String, _session: u64) {}
    fn dictation_done(&self, _host: String, _session: u64, _text: String, _delivered: bool, _notice: String) {}
}

fn text(core: &Core, session: u64) -> String {
    core.screen(LOCAL_HOST.into(), session)
        .map(|s| {
            s.rows
                .iter()
                .map(|r| r.spans.iter().map(|sp| sp.text.as_str()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

#[test]
fn the_local_daemon_is_the_first_host_and_the_window_holds_its_seat() {
    let temp = tempfile::Builder::new().prefix("molf-l").tempdir_in("/tmp").unwrap();
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    molf_daemon::use_holder(env!("CARGO_BIN_EXE_molf-mobile-hold"));
    let daemon = molf_daemon::run_in_process(dirs.clone()).expect("daemon");
    let core = Core::new(Arc::new(MemoryStorage::default()), Arc::new(Quiet::default()), "Mac".into());
    core.connect_local(dirs.as_args(), None, None);
    assert!(until(|| core.hosts().first().is_some_and(|h| h.id == LOCAL_HOST && h.state == HostState::Connected)));

    let (framed, hello) = molf_client::connect(&dirs.socket(), Encoding::MessagePack, "other").unwrap();
    let other = molf_client::Client::start(framed, hello, Box::new(|_| {})).unwrap();
    assert!(
        matches!(other.call_blocking(Call::RegisterGui, WAIT), CallResult::Error(_)),
        "the seat is the Mac window's"
    );

    let session = core.spawn(LOCAL_HOST.into(), 50, 10).expect("spawned");
    assert!(until(|| core.sessions(LOCAL_HOST.into()).iter().any(|s| s.id == session)));
    core.attach(LOCAL_HOST.into(), session, 50, 10);
    core.text(LOCAL_HOST.into(), session, "echo from-the-mac".into());
    core.key(LOCAL_HOST.into(), session, "enter".into(), 0, None);
    assert!(until(|| text(&core, session).contains("\nfrom-the-mac")), "{}", text(&core, session));
    let info = daemon.sessions().into_iter().find(|s| s.id.0 == session).unwrap();
    assert_eq!((info.cols, info.rows), (50, 10), "the window's size, not an observer's");

    core.text(LOCAL_HOST.into(), session, "printf '\\a'".into());
    core.key(LOCAL_HOST.into(), session, "enter".into(), 0, None);
    assert!(until(|| core.screen(LOCAL_HOST.into(), session).is_some_and(|s| s.bells > 0)), "no bell");

    core.text(LOCAL_HOST.into(), session, "printf '\\033]2;titled by molf\\a'; sleep 5".into());
    core.key(LOCAL_HOST.into(), session, "enter".into(), 0, None);
    let title = || core.sessions(LOCAL_HOST.into()).into_iter().find(|s| s.id == session).map(|s| s.title);
    assert!(until(|| title().as_deref() == Some("titled by molf")), "{:?}", title());

    let folder = temp.path().join("state");
    let asked =
        other.call_blocking(Call::OpenWindow { request_id: "r1".into(), cwd: Some(WirePath::new(&folder)) }, WAIT);
    assert!(matches!(asked, CallResult::Ok), "the command line gets its answer: {asked:?}");
    let opened = core.take_opened(LOCAL_HOST.into());
    assert_eq!(opened.len(), 1, "one session to show");
    assert!(core.take_opened(LOCAL_HOST.into()).is_empty(), "taken once");
    assert!(until(|| core.sessions(LOCAL_HOST.into()).iter().any(|s| s.id == opened[0])));

    core.search(LOCAL_HOST.into(), session, "FROM-the".into(), true);
    let searched = || core.screen(LOCAL_HOST.into(), session).and_then(|s| s.search);
    assert!(until(|| searched().is_some_and(|s| s.found == Some(true))), "{:?}", searched());
    let search = searched().unwrap();
    assert!(search.matches.len() >= 2, "the echo and its output: {:?}", search.matches);
    assert!(search.current.is_some_and(|c| search.matches.contains(&c)), "{search:?}");
    core.search(LOCAL_HOST.into(), session, "nowhere-at-all".into(), true);
    assert!(until(|| searched().is_some_and(|s| s.found == Some(false) && s.matches.is_empty())));
    core.search_close(LOCAL_HOST.into(), session);
    assert!(searched().is_none());
}

#[test]
fn nothing_at_the_socket_starts_the_daemon_given() {
    let temp = tempfile::Builder::new().prefix("molf-l").tempdir_in("/tmp").unwrap();
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    let started = temp.path().join("started");
    let fake = temp.path().join("fake-molf");
    std::fs::write(&fake, format!("#!/bin/sh\necho \"$@\" > '{}'\n", started.display())).unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let core = Core::new(Arc::new(MemoryStorage::default()), Arc::new(Quiet::default()), "Mac".into());
    core.connect_local(dirs.as_args(), Some(fake.display().to_string()), None);
    assert!(until(|| started.exists()), "the daemon was not started");
    let args = std::fs::read_to_string(&started).unwrap();
    assert!(args.starts_with("--daemon ") && args.contains(&dirs.runtime.display().to_string()), "{args}");
}

#[test]
fn settings_are_read_over_their_defaults_and_written_with_their_comments() {
    let temp = tempfile::Builder::new().prefix("molf-l").tempdir_in("/tmp").unwrap();
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(dirs.settings_file(), "{\n  // mine\n  \"terminal\": { \"font_size\": 15 }\n}\n").unwrap();
    let core = Core::new(Arc::new(MemoryStorage::default()), Arc::new(Quiet::default()), "Mac".into());
    core.connect_local(dirs.as_args(), None, None);
    let values: serde_json::Value = serde_json::from_str(&core.settings(SettingsFile::Window)).unwrap();
    assert_eq!(values["terminal"]["font_size"], 15);
    assert_eq!(values["appearance"]["dark"], "Ayu Dark", "a default");
    assert_eq!(
        core.set_setting(SettingsFile::Window, vec!["appearance".into(), "mode".into()], "\"dark\"".into()),
        None
    );
    let text = std::fs::read_to_string(dirs.settings_file()).unwrap();
    assert!(text.contains("// mine") && text.contains("\"mode\": \"dark\""), "{text}");
    let daemon: serde_json::Value = serde_json::from_str(&core.settings(SettingsFile::Daemon)).unwrap();
    assert!(daemon["remote"].is_object(), "{daemon}");
}

#[test]
fn what_is_wrong_with_the_daemon_reaches_the_window() {
    let temp = tempfile::Builder::new().prefix("molf-l").tempdir_in("/tmp").unwrap();
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(dirs.daemon_file(), r#"{ "remote": { "enabled": true, "iroh": false, "listen": ["nowhere"] } }"#)
        .unwrap();
    molf_daemon::use_holder(env!("CARGO_BIN_EXE_molf-mobile-hold"));
    let _daemon = molf_daemon::run_in_process(dirs.clone()).expect("daemon");
    let core = Core::new(Arc::new(MemoryStorage::default()), Arc::new(Quiet::default()), "Mac".into());
    core.connect_local(dirs.as_args(), None, None);
    assert!(until(|| core
        .problems(LOCAL_HOST.into())
        .iter()
        .any(|p| p.kind == "remote_listen" && p.place == "nowhere")));
}

#[derive(Default)]
struct Chunks(Mutex<Vec<molf_mobile::MirrorChunk>>);

impl molf_mobile::MirrorSink for Chunks {
    fn chunks(&self, chunks: Vec<molf_mobile::MirrorChunk>) {
        self.0.lock().unwrap().extend(chunks);
    }
}

impl Chunks {
    fn replay(&self) -> Option<(String, (u16, u16))> {
        let mut term: Option<ghostty_vt::Term> = None;
        for chunk in self.0.lock().unwrap().iter() {
            match chunk {
                molf_mobile::MirrorChunk::Snapshot { data } => term = ghostty_vt::Term::restore(data, 10_000).ok(),
                molf_mobile::MirrorChunk::Output { data } => term.as_mut()?.feed(data),
                molf_mobile::MirrorChunk::Resize { cols, rows } => term.as_mut()?.resize(*cols, *rows),
            }
        }
        let term = term?;
        let mut renderer = ghostty_vt::Renderer::new();
        renderer.update(&term);
        let text = renderer
            .frame()
            .rows
            .iter()
            .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        Some((text, term.size()))
    }
}

#[test]
fn the_window_mirrors_a_session_types_into_it_and_sizes_it() {
    let temp = tempfile::Builder::new().prefix("molf-l").tempdir_in("/tmp").unwrap();
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    molf_daemon::use_holder(env!("CARGO_BIN_EXE_molf-mobile-hold"));
    let daemon = molf_daemon::run_in_process(dirs.clone()).expect("daemon");
    let core = Core::new(Arc::new(MemoryStorage::default()), Arc::new(Quiet::default()), "Mac".into());
    core.connect_local(dirs.as_args(), None, None);
    assert!(until(|| core.hosts().first().is_some_and(|h| h.state == HostState::Connected)));

    assert!(core.mirrorable(LOCAL_HOST.into()), "this daemon mirrors");
    let session = core.spawn(LOCAL_HOST.into(), 80, 24).expect("spawned");
    assert!(until(|| core.sessions(LOCAL_HOST.into()).iter().any(|s| s.id == session)));
    let chunks = Arc::new(Chunks::default());
    core.mirror(LOCAL_HOST.into(), session, chunks.clone());
    core.mirror_resize(LOCAL_HOST.into(), session, 60, 15);
    core.mirror_write(LOCAL_HOST.into(), session, b"echo mirrored-$((6*7))\r".to_vec());
    assert!(
        until(|| chunks.replay().is_some_and(|(text, size)| text.contains("\nmirrored-42") && size == (60, 15))),
        "{:?}",
        chunks.replay()
    );
    let info = daemon.sessions().into_iter().find(|s| s.id.0 == session).unwrap();
    assert_eq!((info.cols, info.rows), (60, 15));
    assert!(
        matches!(chunks.0.lock().unwrap().first(), Some(molf_mobile::MirrorChunk::Snapshot { .. })),
        "a snapshot first"
    );

    core.unmirror(LOCAL_HOST.into(), session);
    let before = chunks.0.lock().unwrap().len();
    core.mirror_write(LOCAL_HOST.into(), session, b"echo after\r".to_vec());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(chunks.0.lock().unwrap().len(), before, "nothing after unmirror");
}
