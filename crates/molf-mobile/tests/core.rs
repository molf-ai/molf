//! The phone's core against a daemon in this process, over TCP+TLS (layer
//! 1 of spec/mobile.md): pairing by link, the live list, rescanning,
//! forgetting, and coming back after the daemon restarts.

use std::{
    net::TcpListener,
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use molf_client::{Client, Event};
use molf_mobile::{Core, HostState, Listener, MemoryStorage};
use molf_platform::Dirs;
use molf_proto::*;

const WAIT: Duration = Duration::from_secs(15);

struct Daemon {
    hub: molf_daemon::InProcess,
    dirs: Dirs,
    _temp: tempfile::TempDir,
}

fn daemon_json(config: &Path, port: u16) {
    daemon_json_with(config, port, "");
}

/// The network on, and `extra` — more members of the object — as written.
fn daemon_json_with(config: &Path, port: u16, extra: &str) {
    std::fs::create_dir_all(config).unwrap();
    std::fs::write(
        config.join("daemon.json"),
        format!(r#"{{ "remote": {{ "enabled": true, "iroh": false, "listen": ["127.0.0.1:{port}"] }}{extra} }}"#),
    )
    .unwrap();
}

/// A port nobody holds right now, so a restarted daemon can take the same
/// one and the phone finds it at the address it kept.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn start(port: u16) -> Daemon {
    let temp = tempfile::Builder::new().prefix("molf-m").tempdir_in("/tmp").expect("temp dir");
    start_in(temp, port)
}

fn start_in(temp: tempfile::TempDir, port: u16) -> Daemon {
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    daemon_json(&dirs.config, port);
    molf_daemon::use_holder(env!("CARGO_BIN_EXE_molf-mobile-hold"));
    let hub = molf_daemon::run_in_process(dirs.clone()).expect("daemon");
    assert!(until(|| !hub.remote_addrs().is_empty()), "no listener");
    Daemon { hub, dirs, _temp: temp }
}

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

/// The window's kind of client, to open pairing and to spawn.
fn desk(daemon: &Daemon) -> (Arc<Client>, Receiver<Event>) {
    let (framed, hello) = molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, "desk").unwrap();
    let (tx, rx) = channel();
    let client = Client::start(
        framed,
        hello,
        Box::new(move |e| {
            let _ = tx.send(e);
        }),
    )
    .unwrap();
    (client, rx)
}

fn link_of(desk: &Client) -> String {
    match desk.call_blocking(Call::OpenPairing, WAIT) {
        CallResult::PairingOpened { link, .. } => link,
        other => panic!("OpenPairing: {other:?}"),
    }
}

fn devices(desk: &Client) -> usize {
    match desk.call_blocking(Call::ListDevices, WAIT) {
        CallResult::Devices { devices } => devices.len(),
        other => panic!("ListDevices: {other:?}"),
    }
}

#[derive(Default)]
struct Noted {
    hosts: Mutex<u32>,
    sessions: Mutex<Vec<String>>,
    screens: Mutex<Vec<u64>>,
    settings: Mutex<Vec<String>>,
    notices: Mutex<Vec<String>>,
    attention: Mutex<Vec<(u64, String, Option<molf_mobile::AgentDot>)>>,
    dictations: Mutex<Vec<(u64, String, bool, String)>>,
    chats: Mutex<Vec<u64>>,
    discarded: std::sync::atomic::AtomicBool,
    late: std::sync::atomic::AtomicBool,
}

impl Listener for Noted {
    fn hosts_changed(&self) {
        *self.hosts.lock().unwrap() += 1;
    }
    fn sessions_changed(&self, host: String) {
        self.sessions.lock().unwrap().push(host);
    }
    fn screen_changed(&self, _host: String, session: u64) {
        self.screens.lock().unwrap().push(session);
    }
    fn settings_changed(&self, host: String) {
        self.settings.lock().unwrap().push(host);
    }
    fn notice(&self, _host: String, code: String) {
        self.notices.lock().unwrap().push(code);
    }
    fn attention(&self, _host: String, session: u64, name: String, state: molf_mobile::AgentDot) {
        self.attention.lock().unwrap().push((session, name, Some(state)));
    }
    fn attention_gone(&self, _host: String, session: u64) {
        self.attention.lock().unwrap().push((session, String::new(), None));
    }
    fn dictation_done(&self, _host: String, session: u64, text: String, delivered: bool, failure: String) {
        if self.discarded.load(std::sync::atomic::Ordering::SeqCst) {
            self.late.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.dictations.lock().unwrap().push((session, text, delivered, failure));
    }
    fn chat_changed(&self, _host: String, session: u64) {
        self.chats.lock().unwrap().push(session);
    }
}

fn phone(storage: Arc<MemoryStorage>) -> (Arc<Core>, Arc<Noted>) {
    let noted = Arc::new(Noted::default());
    let core = Core::new(storage, noted.clone(), "Pixel 8".into());
    core.start();
    (core, noted)
}

fn names(core: &Core, host: &str) -> Vec<String> {
    core.sessions(host.to_string()).into_iter().map(|s| s.name).collect()
}

#[test]
fn a_link_pairs_and_the_list_follows_the_daemon_live() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let storage = Arc::new(MemoryStorage::default());
    let (core, noted) = phone(storage.clone());
    assert!(core.hosts().is_empty());
    assert!(core.fingerprint().is_none(), "an identity before the first pairing");

    let host = core.pair(link_of(&desk)).expect("paired");
    assert_eq!(devices(&desk), 1);
    assert!(core.fingerprint().is_some());
    let hosts = core.hosts();
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].id, host);
    assert_eq!(hosts[0].name, molf_platform::host::name());
    assert!(until(|| core.hosts()[0].state == HostState::Connected), "not connected: {:?}", core.hosts());
    assert!(storage.bytes().is_some(), "nothing was saved");

    // A session started from the window shows up, renamed follows, gone goes.
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = match desk.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(&folder),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            name: Some("from the desk".into()),
            colors: None,
            palette: None,
            accents: Default::default(),
        }),
        WAIT,
    ) {
        CallResult::Spawned { session } => session,
        other => panic!("spawn: {other:?}"),
    };
    assert!(until(|| names(&core, &host) == vec!["from the desk".to_string()]), "{:?}", names(&core, &host));
    assert_eq!(core.hosts()[0].sessions, 1);
    assert!(matches!(
        desk.call_blocking(Call::Rename { session: session.id, name: Some("renamed".into()) }, WAIT),
        CallResult::Ok
    ));
    assert!(until(|| names(&core, &host) == vec!["renamed".to_string()]));
    assert!(matches!(
        desk.call_blocking(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false }, WAIT),
        CallResult::Ok
    ));
    assert!(until(|| names(&core, &host).is_empty()));
    assert!(noted.sessions.lock().unwrap().iter().all(|h| *h == host));
    assert!(*noted.hosts.lock().unwrap() > 0);
}

#[test]
fn a_second_link_of_the_same_daemon_refreshes_addresses_without_pairing_again() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert_eq!(devices(&desk), 1);
    let again = link_of(&desk);
    // Another address in the link: what the phone keeps is the link's.
    let port = daemon.hub.remote_addrs()[0].port();
    let doctored =
        again.replace(&format!("addr=127.0.0.1:{port}"), &format!("addr=127.0.0.2:{port}&addr=127.0.0.1:{port}"));
    assert_ne!(doctored, again);
    assert_eq!(core.pair(doctored).expect("known host"), host);
    assert_eq!(devices(&desk), 1, "the device was paired twice");
    assert_eq!(core.hosts()[0].addrs.len(), 2, "{:?}", core.hosts());
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    // The second code was not used: it still works for another phone.
    let (other, _) = phone(Arc::new(MemoryStorage::default()));
    assert!(other.pair(again).is_ok(), "the unused code was spent");
    assert_eq!(devices(&desk), 2);
}

#[test]
fn a_used_or_wrong_link_is_refused_and_nothing_is_kept() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    assert_eq!(core.pair("https://example.com".into()), Err(molf_mobile::CoreError::NotAPairingLink));
    let link = link_of(&desk);
    let wrong = link.replace("secret=", "secret=0000");
    let wrong = format!("{}{}", &wrong[..wrong.find("secret=").unwrap() + 7], "0".repeat(32))
        + &wrong[wrong.find("&name=").unwrap()..];
    assert_eq!(core.pair(wrong), Err(molf_mobile::CoreError::PairingRefused));
    assert!(core.hosts().is_empty());
    assert_eq!(devices(&desk), 0);
    // That attempt closed the window; a fresh code pairs.
    assert!(core.pair(link_of(&desk)).is_ok());
    // Nobody at the address: unreachable, and nothing kept.
    let (other, _) = phone(Arc::new(MemoryStorage::default()));
    let dead = link_of(&desk).replace(&format!("127.0.0.1:{}", daemon.hub.remote_addrs()[0].port()), "127.0.0.1:1");
    assert_eq!(other.pair(dead), Err(molf_mobile::CoreError::Unreachable));
    assert!(other.hosts().is_empty());
}

#[test]
fn forgetting_ends_the_connection_and_the_daemon_still_knows_the_device() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    core.forget(host.clone());
    assert!(core.hosts().is_empty());
    assert!(core.sessions(host).is_empty());
    assert_eq!(devices(&desk), 1, "Forget is the phone's alone");
}

#[test]
fn the_stored_state_brings_identity_and_hosts_back() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let storage = Arc::new(MemoryStorage::default());
    let (core, _) = phone(storage.clone());
    let host = core.pair(link_of(&desk)).expect("paired");
    let fingerprint = core.fingerprint().unwrap();
    core.stop();
    drop(core);

    let (again, _) = phone(MemoryStorage::with(storage.bytes().unwrap()));
    assert_eq!(again.fingerprint(), Some(fingerprint), "a new identity: a second device");
    assert_eq!(again.hosts().len(), 1);
    assert_eq!(again.hosts()[0].id, host);
    // And it logs in with the certificate alone: no pairing, one device.
    assert!(until(|| again.hosts()[0].state == HostState::Connected), "{:?}", again.hosts());
    assert_eq!(devices(&desk), 1);
}

#[test]
fn the_list_comes_back_by_itself_after_the_daemon_restarts() {
    let port = free_port();
    let daemon = start(port);
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));

    // Stopped on purpose: the phone sees it go and keeps trying.
    desk.send(Call::Shutdown);
    assert!(until(|| daemon.hub.has_left()));
    assert!(until(|| core.hosts()[0].state != HostState::Connected));
    let temp = daemon._temp;
    drop(daemon.hub);
    std::thread::sleep(Duration::from_millis(500));

    // The same directories: the same key, the same devices, the same port.
    let daemon = start_in(temp, port);
    let (desk, _) = self::desk(&daemon);
    assert!(until(|| core.hosts()[0].state == HostState::Connected), "{:?}", core.hosts());
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let spawned = desk.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(&folder),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            name: Some("after".into()),
            colors: None,
            palette: None,
            accents: Default::default(),
        }),
        WAIT,
    );
    assert!(matches!(spawned, CallResult::Spawned { .. }));
    assert!(until(|| names(&core, &host) == vec!["after".to_string()]), "{:?}", names(&core, &host));
}

#[test]
fn a_return_cuts_the_wait_between_attempts_short() {
    let port = free_port();
    let daemon = start(port);
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));

    desk.send(Call::Shutdown);
    assert!(until(|| daemon.hub.has_left()));
    let temp = daemon._temp;
    drop(daemon.hub);
    std::thread::sleep(Duration::from_secs(9));

    let daemon = start_in(temp, port);
    let back = Instant::now();
    core.background();
    core.foreground();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && core.hosts()[0].state != HostState::Connected {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(core.hosts()[0].state, HostState::Connected, "still waiting {:?} after the return", back.elapsed());
    drop(daemon);
}

fn spawn(desk: &Client, folder: &Path, name: &str) -> SessionInfo {
    match desk.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(folder),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            name: Some(name.into()),
            colors: None,
            palette: None,
            accents: Default::default(),
        }),
        WAIT,
    ) {
        CallResult::Spawned { session } => session,
        other => panic!("spawn: {other:?}"),
    }
}

/// The daemon's viewport as the phone holds it, without the rows around it.
fn screen_text(core: &Core, host: &str, session: u64) -> String {
    core.screen(host.to_string(), session)
        .map(|s| {
            s.rows
                .iter()
                .skip((s.scroll_offset - s.first_row) as usize)
                .take(s.scroll_len as usize)
                .map(|r| r.spans.iter().map(|sp| sp.text.as_str()).collect::<String>().trim_end().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// The daemon's own picture of the session, read by an observer that
/// looks and leaves (DM10).
fn daemon_text(desk: &Client, id: SessionId) -> String {
    let text = match desk.call_blocking(
        Call::Attach { session: id, cols: 60, rows: 20, interval_ms: None, observer: true, overscan: 0 },
        WAIT,
    ) {
        CallResult::Screen { screen } => screen
            .rows
            .iter()
            .map(|molf_proto::Row(_, line)| {
                line.iter().map(|sp| sp.text.as_str()).collect::<String>().trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => format!("{other:?}"),
    };
    let _ = desk.call_blocking(Call::Detach { session: id }, WAIT);
    text
}

fn size_of(daemon: &Daemon, id: SessionId) -> (u16, u16) {
    let info = daemon.hub.sessions().into_iter().find(|s| s.id == id).unwrap();
    (info.cols, info.rows)
}

#[test]
fn a_showing_draws_the_screen_and_types_into_it_at_its_own_size() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));

    // The extra key rows came with the connection (MB6).
    assert!(until(|| core.extra_keys(host.clone()).is_some()));
    assert_eq!(core.extra_keys(host.clone()).unwrap()[0].keys[0].key, "esc");
    assert!(noted.settings.lock().unwrap().contains(&host));
    assert!(!core.voice_enabled(host.clone()), "voice is off until daemon.json says (V8)");

    core.attach(host.clone(), session.id.0, 40, 12);
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some()), "no screen");
    let screen = core.screen(host.clone(), session.id.0).unwrap();
    assert_eq!((screen.cols, screen.scroll_len), (40, 12), "the phone's size");
    assert!(until(|| size_of(&daemon, session.id) == (40, 12)));

    // Typed from the phone: the echo is on the phone's screen.
    core.text(host.clone(), session.id.0, "echo from-the-phone".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(
        until(|| screen_text(&core, &host, session.id.0).contains("from-the-phone")),
        "{}",
        screen_text(&core, &host, session.id.0)
    );
    assert!(noted.screens.lock().unwrap().contains(&session.id.0));

    // The desk types: the pty is the desk's size, and the phone's copy
    // follows as a full screen of that size.
    desk.input(session.id, session.incarnation, InputEvent::Text { text: "echo from-the-desk".into() });
    desk.input(
        session.id,
        session.incarnation,
        InputEvent::Key(KeyInput { key: "enter".into(), mods: 0, text: None, action: KeyAction::Press }),
    );
    // The desk holds no attachment here, so its input alone does not
    // resize; a phone `Resize` does (MB7).
    core.resize(host.clone(), session.id.0, 60, 20);
    assert!(until(|| size_of(&daemon, session.id) == (60, 20)));
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some_and(|s| s.cols == 60)));

    // A paste is one piece; the shell's bracketed paste keeps the text in
    // the line until Enter, as the phone's text line sends it (MB6).
    core.paste(host.clone(), session.id.0, "echo pasted-whole".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(until(|| screen_text(&core, &host, session.id.0).contains("\npasted-whole\n")));

    // A swipe moves the picture at once, by a fraction of a row, over the
    // rows the phone holds above its screen; the daemon's viewport follows
    // to the whole row, and the scrollbar says it is off the bottom.
    core.paste(host.clone(), session.id.0, "seq 1 100; echo seq-done".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(
        until(|| screen_text(&core, &host, session.id.0).contains("\nseq-done\n")),
        "phone:\n{}\n--- daemon:\n{}",
        screen_text(&core, &host, session.id.0),
        daemon_text(&desk, session.id)
    );
    let before = core.screen(host.clone(), session.id.0).unwrap();
    assert_eq!(
        before.first_row + 3 * 20,
        before.scroll_offset,
        "three of the resized screen's worth above it, over a network"
    );
    let moved = core.scroll(host.clone(), session.id.0, -0.5, 0, 0).expect("a position");
    assert_eq!((moved.top, moved.fraction), (before.scroll_offset - 1, 0.5), "half a row, at once");
    core.scroll(host.clone(), session.id.0, -9.5, 0, 0);
    let rest = core.scroll_settle(host.clone(), session.id.0).expect("a position");
    assert_eq!((rest.top, rest.fraction), (before.scroll_offset - 10, 0.0));
    assert!(
        until(|| {
            core.screen(host.clone(), session.id.0)
                .is_some_and(|s| s.scroll_offset + s.scroll_len < s.scroll_total && !s.mouse)
                && !screen_text(&core, &host, session.id.0).contains("seq-done")
                && screen_text(&core, &host, session.id.0).contains("\n90\n")
        }),
        "{}",
        screen_text(&core, &host, session.id.0)
    );

    // A program with the mouse (D107): the swipe is its wheel, pressed
    // once a row over the finger's cell, and the viewport stays put.
    core.paste(host.clone(), session.id.0, "printf '\\033[?1000h\\033[?1006h'; /bin/cat -v".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some_and(|s| s.mouse)), "mouse mode not seen");
    core.scroll(host.clone(), session.id.0, -1.5, 3, 2);
    core.scroll(host.clone(), session.id.0, -0.5, 3, 2);
    core.scroll(host.clone(), session.id.0, 1.0, 3, 2);
    assert!(
        until(|| screen_text(&core, &host, session.id.0).contains("^[[<64;4;3M^[[<64;4;3M^[[<65;4;3M")),
        "{}",
        screen_text(&core, &host, session.id.0)
    );
    core.key(host.clone(), session.id.0, "c".into(), 2, Some("c".into()));
    core.mark_seen(host.clone(), session.id.0);

    // Detached: no more screens; a wrong session is a notice, not a crash.
    core.detach(host.clone(), session.id.0);
    assert!(core.screen(host.clone(), session.id.0).is_none());
    core.attach(host.clone(), 12345, 40, 12);
    assert!(until(|| noted.notices.lock().unwrap().contains(&"no_such_session".to_string())));
}

#[test]
fn a_word_is_taken_whole_and_copied_by_the_daemon_until_the_history_moves() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "copy");
    assert!(until(|| !names(&core, &host).is_empty()));
    core.attach(host.clone(), session.id.0, 60, 12);
    core.paste(host.clone(), session.id.0, "echo alpha ./src/main_file.rs omega".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(until(|| screen_text(&core, &host, session.id.0).contains("\nalpha ./src/main_file.rs omega")));

    let screen = core.screen(host.clone(), session.id.0).unwrap();
    let index = screen
        .rows
        .iter()
        .position(|r| r.spans.iter().map(|s| s.text.as_str()).collect::<String>().starts_with("alpha ./src"))
        .expect("the output row");
    let row = screen.first_row + index as u64;
    let word = core.word_at(host.clone(), session.id.0, row, 9).expect("a word under the finger");
    assert_eq!((word.start_row, word.start_col, word.end_row, word.end_col), (row, 6, row, 23));
    assert_eq!(core.copy_selection(host.clone(), session.id.0, word).as_deref(), Some("./src/main_file.rs"));
    assert!(core.word_at(host.clone(), session.id.0, u64::MAX, 0).is_none(), "a row the phone does not hold");

    core.resize(host.clone(), session.id.0, 30, 12);
    assert!(until(|| size_of(&daemon, session.id) == (30, 12)));
    assert_eq!(core.copy_selection(host.clone(), session.id.0, word), None, "the rows mean other text now");
    assert!(noted.notices.lock().unwrap().contains(&"stale".to_string()));
}

#[test]
fn a_link_under_the_finger_is_taken_whole_with_its_address() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "link");
    assert!(until(|| !names(&core, &host).is_empty()));
    core.attach(host.clone(), session.id.0, 70, 12);
    core.paste(host.clone(), session.id.0, "echo see https://example.com/a/b?c=d. then".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(until(|| screen_text(&core, &host, session.id.0).contains("\nsee https://example.com")));

    let screen = core.screen(host.clone(), session.id.0).unwrap();
    let index = screen
        .rows
        .iter()
        .position(|r| r.spans.iter().map(|s| s.text.as_str()).collect::<String>().starts_with("see https"))
        .expect("the output row");
    let row = screen.first_row + index as u64;
    let link = core.link_range_at(host.clone(), session.id.0, row, 20).expect("a link under the finger");
    assert_eq!(link.url, "https://example.com/a/b?c=d");
    assert_eq!((link.range.start_col, link.range.end_col), (4, 30));
    assert_eq!(
        core.copy_selection(host.clone(), session.id.0, link.range).as_deref(),
        Some("https://example.com/a/b?c=d")
    );
    assert!(core.link_range_at(host.clone(), session.id.0, row, 1).is_none(), "a plain word");
}

#[test]
fn a_showing_survives_a_reconnect_with_a_full_screen() {
    let port = free_port();
    let daemon = start(port);
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    core.attach(host.clone(), session.id.0, 40, 12);
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some()));

    desk.send(Call::Shutdown);
    assert!(until(|| daemon.hub.has_left()));
    let temp = daemon._temp;
    drop(daemon.hub);
    std::thread::sleep(Duration::from_millis(500));
    let daemon = start_in(temp, port);
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    // The session came back as a clean shell; the showing is attached
    // again by itself and shows its new screen.
    assert!(
        until(|| {
            core.screen(host.clone(), session.id.0).is_some_and(|s| s.cols == 40)
                && !screen_text(&core, &host, session.id.0).is_empty()
        }),
        "{}",
        screen_text(&core, &host, session.id.0)
    );
    assert!(daemon.hub.has_session(session.id));
}

#[test]
fn the_phone_starts_names_pins_and_stops_sessions() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));

    // A new shell in the daemon's home, at the phone's size: the desk
    // sees it too. The phone shows it from `~`, the daemon's.
    let id = core.spawn(host.clone(), 40, 12).expect("spawned");
    assert!(until(|| daemon.hub.has_session(SessionId(id))));
    assert!(until(|| core.sessions(host.clone()).iter().any(|s| s.id == id && s.cwd == "~")));
    assert_eq!(size_of(&daemon, SessionId(id)), (40, 12));

    core.rename(host.clone(), id, Some("from the phone".into()));
    assert!(until(|| names(&core, &host).contains(&"from the phone".to_string())));
    core.rename(host.clone(), id, None);
    assert!(until(|| !names(&core, &host).contains(&"from the phone".to_string())));

    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let other = spawn(&desk, &folder, "other");
    assert!(until(|| core.sessions(host.clone()).len() == 2));
    // Outside the home, the folder is shown whole.
    let home = std::fs::canonicalize(std::env::var("HOME").unwrap()).unwrap();
    if !other.cwd.as_path().starts_with(&home) {
        let shown = core.sessions(host.clone()).into_iter().find(|s| s.id == other.id.0).unwrap().cwd;
        assert_eq!(shown, other.cwd.display());
    }
    core.set_pinned(host.clone(), other.id.0, true);
    assert!(until(|| core.sessions(host.clone()).first().is_some_and(|s| s.id == other.id.0 && s.pinned)));
    core.set_pinned(host.clone(), other.id.0, false);
    assert!(until(|| core.sessions(host.clone()).last().is_some_and(|s| s.id == other.id.0 && !s.pinned)));
    // Dragged to the top of its section: the order is the person's (S3).
    core.reorder(host.clone(), other.id.0, 0, false);
    assert!(until(|| core.sessions(host.clone()).first().is_some_and(|s| s.id == other.id.0 && !s.pinned)));

    core.stop_session(host.clone(), id);
    assert!(until(|| !daemon.hub.has_session(SessionId(id))));
    assert!(until(|| core.sessions(host.clone()).len() == 1));
    // A stop of a session that is gone is a notice, not silence.
    core.stop_session(host.clone(), id);
    core.rename(host.clone(), id, Some("gone".into()));
    assert!(until(|| noted.notices.lock().unwrap().contains(&"no_such_session".to_string())));
}

#[test]
fn the_background_detaches_showings_and_the_return_attaches_them_again() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    core.attach(host.clone(), session.id.0, 40, 12);
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some()));
    let before = noted.screens.lock().unwrap().len();

    // In the background: no screens come, the connection is still there.
    core.background();
    std::thread::sleep(Duration::from_millis(500));
    let quiet = noted.screens.lock().unwrap().len();
    desk.input(session.id, session.incarnation, InputEvent::Text { text: "echo while-away".into() });
    desk.input(
        session.id,
        session.incarnation,
        InputEvent::Key(KeyInput { key: "enter".into(), mods: 0, text: None, action: KeyAction::Press }),
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(noted.screens.lock().unwrap().len(), quiet, "screens kept coming in the background");
    assert_eq!(core.hosts()[0].state, HostState::Connected, "closed before the grace");
    let _ = before;

    // Back: the showing is attached again and shows what was printed.
    core.foreground();
    assert!(
        until(|| screen_text(&core, &host, session.id.0).contains("while-away")),
        "{}",
        screen_text(&core, &host, session.id.0)
    );
    assert_eq!(core.hosts()[0].state, HostState::Connected);
}

#[test]
fn a_network_change_remakes_the_connection_at_once() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    core.attach(host.clone(), session.id.0, 40, 12);
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some()));
    let devices_before = devices(&desk);
    core.network_changed();
    assert!(until(|| core.hosts()[0].state == HostState::Connecting || core.hosts()[0].state == HostState::Connected));
    // Connected again with the same certificate, the showing whole.
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some_and(|s| s.generation > 0)));
    assert_eq!(devices(&desk), devices_before);
    assert!(until(|| {
        desk.input(session.id, session.incarnation, InputEvent::Text { text: "echo after-change\n".into() });
        screen_text(&core, &host, session.id.0).contains("after-change")
    }));
}

#[test]
fn an_agent_that_waits_is_news_once_and_taken_back_when_seen() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "agent");
    assert!(until(|| !names(&core, &host).is_empty()));

    let event = |signal| molf_agents::HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        run: "r1".into(),
        agent: molf_agents::Agent::Claude,
        signal,
    };
    daemon.hub.agent_event(event(molf_agents::Signal::Started));
    daemon.hub.agent_event(event(molf_agents::Signal::Working));
    daemon.hub.agent_event(event(molf_agents::Signal::Waiting { what: "permission".into(), ask: None }));
    assert!(until(|| noted
        .attention
        .lock()
        .unwrap()
        .iter()
        .any(|(s, _, k)| *s == session.id.0 && *k == Some(molf_mobile::AgentDot::Waiting))));
    let count = noted.attention.lock().unwrap().len();
    // The same state again: no second note.
    daemon.hub.agent_event(event(molf_agents::Signal::Waiting { what: "permission".into(), ask: None }));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(noted.attention.lock().unwrap().len(), count);
    // Seen from the phone: the note is taken back.
    core.mark_seen(host.clone(), session.id.0);
    assert!(until(|| noted.attention.lock().unwrap().iter().any(|(s, _, k)| *s == session.id.0 && k.is_none())));
    assert_eq!(core.hosts()[0].waiting, 0);
}

#[test]
fn the_phone_learns_what_an_agent_asks_since_when_and_whether_it_needs_you() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let asking = spawn(&desk, &folder, "asking");
    let finished = spawn(&desk, &folder, "finished");
    assert!(until(|| names(&core, &host).len() == 2));
    let event = |session: &SessionInfo, signal| molf_agents::HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        run: format!("r{}", session.id.0),
        agent: molf_agents::Agent::Claude,
        signal,
    };
    let before = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let edit = molf_agents::Ask::Edit("/p/src/remote.rs".into());
    daemon.hub.agent_event(event(&asking, molf_agents::Signal::Working));
    daemon.hub.agent_event(event(&asking, molf_agents::Signal::Waiting { what: "Edit".into(), ask: Some(edit) }));
    daemon.hub.agent_event(event(&finished, molf_agents::Signal::Working));
    daemon.hub.agent_event(event(&finished, molf_agents::Signal::Done));
    let agent_of = |id: u64| core.sessions(host.clone()).into_iter().find(|s| s.id == id).and_then(|s| s.agent);
    assert!(until(|| agent_of(asking.id.0).is_some_and(|a| a.ask.is_some())));
    let asked = agent_of(asking.id.0).unwrap();
    assert_eq!(asked.ask, Some(molf_mobile::AgentAsk::Edit { path: "/p/src/remote.rs".into() }));
    assert!(asked.since.is_some_and(|since| since >= before));
    assert!(until(|| core.hosts()[0].needs_you == 2));
    assert_eq!(core.hosts()[0].waiting, 1, "Android's count is still waiting and unseen only");
    core.mark_seen(host.clone(), finished.id.0);
    assert!(until(|| core.hosts()[0].needs_you == 1));
    core.mark_seen(host.clone(), asking.id.0);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(core.hosts()[0].needs_you, 1, "a question looked at is still unanswered");
}

#[test]
fn a_dictation_goes_to_the_daemons_service_and_says_why_it_cannot() {
    if std::env::var_os(molf_voice::gemini::API_KEY_VARIABLE).is_some() {
        eprintln!("skipped: GEMINI_API_KEY is set");
        return;
    }
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "dictate");
    assert!(until(|| !names(&core, &host).is_empty()));

    // Off until daemon.json says so (V8), and the phone hears of it live.
    assert!(!core.voice_enabled(host.clone()));
    let port = daemon.hub.remote_addrs()[0].port();
    daemon_json_with(&daemon.dirs.config, port, r#", "voice": { "enabled": true }"#);
    assert!(until(|| core.voice_enabled(host.clone())), "voice was not switched on");

    core.dictation_start(host.clone(), session.id.0);
    let loud: Vec<u8> = (0..16_000u32).flat_map(|i| ((i % 40) as i16 * 800 - 16_000).to_le_bytes()).collect();
    assert!(core.dictation_feed(vec![0; 3200]) < 0.01);
    assert!(core.dictation_feed(loud) > 0.3);
    assert!((core.dictation_seconds() - 1.1).abs() < 0.05, "{}", core.dictation_seconds());
    // Without a key the daemon says so instead of asking (V7); the call
    // itself reached the service's door.
    core.dictation_stop();
    let done = noted.dictations.lock().unwrap().clone();
    assert_eq!(done.len(), 1);
    assert_eq!((done[0].0, done[0].2, done[0].3.as_str()), (session.id.0, false, "voice_no_api_key"));

    // Discarded: nothing is sent, nothing is said.
    core.dictation_start(host.clone(), session.id.0);
    core.dictation_feed(vec![0; 3200]);
    core.dictation_discard();
    core.dictation_stop();
    assert_eq!(noted.dictations.lock().unwrap().len(), 1);

    // Over the ceiling: what does not fit is dropped, the rest still goes.
    core.dictation_start(host.clone(), session.id.0);
    core.dictation_feed(vec![0; molf_voice::MAX_AUDIO_BYTES]);
    core.dictation_feed(vec![0; 4]);
    assert!(core.dictation_seconds() * 32_000.0 <= molf_voice::MAX_AUDIO_BYTES as f32);
    core.dictation_stop();
    let done = noted.dictations.lock().unwrap().clone();
    assert_eq!(done.len(), 2);
    assert_ne!(done[1].3, "voice_too_long", "the ceiling was not kept");
}

/// Asks the core back from inside its callback, as the app does: Kotlin's
/// `hostsChanged` reads `core.hosts()` on the thread that told it.
#[derive(Default)]
struct Echo {
    core: std::sync::OnceLock<std::sync::Weak<Core>>,
}

impl Listener for Echo {
    fn hosts_changed(&self) {
        if let Some(core) = self.core.get().and_then(std::sync::Weak::upgrade) {
            let _ = core.hosts();
        }
    }
    fn sessions_changed(&self, _host: String) {}
    fn screen_changed(&self, _host: String, _session: u64) {}
    fn settings_changed(&self, _host: String) {}
    fn notice(&self, _host: String, _code: String) {}
    fn attention(&self, _host: String, _session: u64, _name: String, _state: molf_mobile::AgentDot) {}
    fn attention_gone(&self, _host: String, _session: u64) {}
    fn dictation_done(&self, _host: String, _session: u64, _text: String, _delivered: bool, _failure: String) {}
    fn chat_changed(&self, _host: String, _session: u64) {}
}

#[test]
fn a_dictation_thrown_away_while_the_service_listens_says_nothing() {
    if std::env::var_os(molf_voice::gemini::API_KEY_VARIABLE).is_some() {
        eprintln!("skipped: GEMINI_API_KEY is set");
        return;
    }
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let session = spawn(&desk, daemon.dirs.state.parent().unwrap(), "dictate");
    let port = daemon.hub.remote_addrs()[0].port();
    daemon_json_with(&daemon.dirs.config, port, r#", "voice": { "enabled": true }"#);
    assert!(until(|| core.voice_enabled(host.clone())));

    core.dictation_start(host.clone(), session.id.0);
    core.dictation_feed(vec![0; molf_voice::MAX_AUDIO_BYTES - 44]);
    let stopping = {
        let core = core.clone();
        std::thread::spawn(move || core.dictation_stop())
    };
    std::thread::sleep(Duration::from_millis(5));
    core.dictation_discard();
    noted.discarded.store(true, std::sync::atomic::Ordering::SeqCst);
    stopping.join().unwrap();
    assert!(!noted.late.load(std::sync::atomic::Ordering::SeqCst), "the service's answer came through a discard");

    noted.discarded.store(false, std::sync::atomic::Ordering::SeqCst);
    let before = noted.dictations.lock().unwrap().len();
    core.dictation_start(host.clone(), session.id.0);
    core.dictation_feed(vec![0; 3200]);
    core.dictation_stop();
    assert_eq!(
        noted.dictations.lock().unwrap().len(),
        before + 1,
        "a discard long past still let the next one through"
    );
}

#[test]
fn a_callback_that_asks_the_core_back_never_locks_it_up() {
    let (first, second) = (start(free_port()), start(free_port()));
    let (desk_a, _) = desk(&first);
    let (desk_b, _) = desk(&second);
    let echo = Arc::new(Echo::default());
    let core = Core::new(Arc::new(MemoryStorage::default()), echo.clone(), "Pixel 8".into());
    let _ = echo.core.set(Arc::downgrade(&core));
    core.start();
    core.pair(link_of(&desk_a)).expect("paired");
    let again = link_of(&desk_b);
    core.pair(again.clone()).expect("paired");
    assert!(until(|| core.hosts().iter().all(|h| h.state == HostState::Connected)));

    // One host's connection is remade over and over, so its thread keeps
    // saying so, while the other's link is made anew from this side.
    let (done, finished) = channel();
    let churn = core.clone();
    std::thread::spawn(move || {
        for _ in 0..200 {
            churn.network_changed();
            churn.pair(again.clone()).expect("known link");
            churn.foreground();
        }
        let _ = done.send(());
    });
    assert!(finished.recv_timeout(Duration::from_secs(120)).is_ok(), "the core locked up");
}

/// The absolute row the phone holds with this text in it, and the column
/// the text starts at.
fn find_row(core: &Core, host: &str, session: u64, needle: &str) -> Option<(u64, u16)> {
    let screen = core.screen(host.to_string(), session)?;
    screen.rows.iter().enumerate().find_map(|(index, row)| {
        let text: String = row.spans.iter().map(|sp| sp.text.as_str()).collect();
        text.find(needle).map(|at| (screen.first_row + index as u64, at as u16))
    })
}

#[test]
fn a_selection_copies_a_wrapped_line_whole_and_rows_the_phone_never_held() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    let id = session.id.0;
    core.attach(host.clone(), id, 20, 8);
    assert!(until(|| core.screen(host.clone(), id).is_some_and(|s| s.cols == 20)));

    // A line of 41 characters on a screen of 20: three rows, one line.
    core.paste(host.clone(), id, "printf 'first-%030d-last\\n' 7".into());
    core.key(host.clone(), id, "enter".into(), 0, None);
    assert!(until(|| find_row(&core, &host, id, "07-las").is_some()), "{}", screen_text(&core, &host, id));
    let (first_row, _) = find_row(&core, &host, id, "first-00").unwrap();
    // 20, 20 and the last `t`.
    let last_row = first_row + 2;

    // A long press on the start takes the word as far as the row goes; the
    // end handle carried to the end of the line takes the rest.
    let word = core.select_word(host.clone(), id, 2.3, first_row).expect("a word");
    assert_eq!((word.start_row, word.start_col, word.end_row, word.end_col), (first_row, 0, first_row, 19));
    core.select_hold(host.clone(), id, true);
    let held = core.select_extend(host.clone(), id, 0.6, last_row).expect("grown");
    assert_eq!((held.end_row, held.end_col), (last_row, 0));
    assert_eq!(core.selection(host.clone(), id), Some(held));
    assert_eq!(
        core.selection_text(host.clone(), id, core.selection_take(host.clone(), id).expect("a selection")).as_deref(),
        Some("first-000000000000000000000000000007-last"),
        "the daemon joins the wrapped rows into the line they are"
    );

    assert_eq!(core.selection(host.clone(), id), None, "copying ended it");

    // Typing ends a selection, as on the desk.
    core.select_word(host.clone(), id, 2.3, first_row).expect("a word");
    core.text(host.clone(), id, " ".into());
    assert_eq!(core.selection(host.clone(), id), None);
    core.key(host.clone(), id, "backspace".into(), 0, None);

    // History: the start is chosen while scrolled back, the end after
    // coming down, far from the rows the phone holds around its screen.
    core.paste(host.clone(), id, "seq 1 60; echo seq-done".into());
    core.key(host.clone(), id, "enter".into(), 0, None);
    assert!(until(|| screen_text(&core, &host, id).contains("\nseq-done")), "{}", screen_text(&core, &host, id));
    for _ in 0..8 {
        core.scroll(host.clone(), id, -8.0, 0, 0);
        std::thread::sleep(Duration::from_millis(100));
    }
    core.scroll_settle(host.clone(), id);
    assert!(until(|| find_row(&core, &host, id, "first-00").is_some()), "{}", screen_text(&core, &host, id));
    let (three, _) = until_some(|| {
        let screen = core.screen(host.clone(), id)?;
        screen.rows.iter().enumerate().find_map(|(index, row)| {
            let text: String = row.spans.iter().map(|sp| sp.text.as_str()).collect();
            (text.trim_end() == "3").then(|| (screen.first_row + index as u64, 0u16))
        })
    });
    core.select_word(host.clone(), id, 0.2, three).expect("a word");
    for _ in 0..8 {
        core.scroll(host.clone(), id, 8.0, 0, 0);
        std::thread::sleep(Duration::from_millis(100));
    }
    core.scroll_settle(host.clone(), id);
    assert!(until(|| find_row(&core, &host, id, "seq-done").is_some()));
    let (done, _) = find_row(&core, &host, id, "seq-done").unwrap();
    assert!(core.screen(host.clone(), id).unwrap().first_row > three, "row 3 is not held any more");
    core.select_hold(host.clone(), id, true);
    core.select_extend(host.clone(), id, 1.9, done - 1).expect("grown");
    let text = core
        .selection_text(host.clone(), id, core.selection_take(host.clone(), id).expect("a selection"))
        .expect("read by the daemon");
    let expected: Vec<String> = (3..=60).map(|n| n.to_string()).collect();
    assert_eq!(text, expected.join("\n"));

    // Output over a selected row takes the selection away: it would copy
    // other text than it shows. The prompt row is the one the next command
    // is typed on — from the desk here, which is not the phone's typing and
    // does not end a selection by itself. It is found by the cursor, not by
    // counting from `seq-done`: the login shell's own prompt may take more
    // than one row.
    let prompt = until_some(|| {
        let screen = core.screen(host.clone(), id)?;
        let cursor = screen.cursor.filter(|cursor| cursor.col > 0)?;
        Some(screen.scroll_offset + u64::from(cursor.row))
    });
    core.select_word(host.clone(), id, 0.2, prompt).expect("a word");
    assert!(core.selection(host.clone(), id).is_some());
    desk.input(session.id, session.incarnation, InputEvent::Text { text: "echo x".into() });
    assert!(
        until(|| core.selection(host.clone(), id).is_none()),
        "a rewritten row drops it: row {prompt} {:?}\n{}",
        core.selection(host.clone(), id),
        screen_text(&core, &host, id)
    );

    // A selection on rows nobody writes to survives output below it; a
    // cleared history renumbers every row and drops it.
    core.key(host.clone(), id, "enter".into(), 0, None);
    core.select_word(host.clone(), id, 0.2, three + 20).expect("a word");
    core.paste(host.clone(), id, "echo more".into());
    core.key(host.clone(), id, "enter".into(), 0, None);
    assert!(until(|| screen_text(&core, &host, id).contains("\nmore")));
    assert!(core.selection(host.clone(), id).is_none(), "typing on the phone ended it");
    core.select_word(host.clone(), id, 0.2, three + 20).expect("a word");
    desk.input(session.id, session.incarnation, InputEvent::Text { text: "echo again\r".into() });
    assert!(until(|| screen_text(&core, &host, id).contains("\nagain")));
    assert!(core.selection(host.clone(), id).is_some(), "output below it leaves it be");
    core.paste(host.clone(), id, "clear".into());
    core.key(host.clone(), id, "enter".into(), 0, None);
    assert!(until(|| core.selection(host.clone(), id).is_none()), "a cleared history drops it");
    assert!(noted.notices.lock().unwrap().is_empty(), "{:?}", noted.notices.lock().unwrap());
}

fn until_some<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let mut found = None;
    assert!(until(|| {
        found = check();
        found.is_some()
    }));
    found.unwrap()
}

#[test]
fn a_held_handle_at_the_edge_keeps_the_selection_while_the_picture_scrolls() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    let id = session.id.0;
    core.attach(host.clone(), id, 52, 20);
    assert!(until(|| core.screen(host.clone(), id).is_some_and(|s| s.cols == 52)));
    core.paste(host.clone(), id, "seq -f ::::::n%g 1 300".into());
    core.key(host.clone(), id, "enter".into(), 0, None);
    assert!(until(|| find_row(&core, &host, id, "n300").is_some()));
    let (row, _) = find_row(&core, &host, id, "n300").unwrap();
    core.select_word(host.clone(), id, 7.2, row).expect("a word");
    core.select_hold(host.clone(), id, false);
    // What the view does each frame while the finger rests at the top.
    for _ in 0..200 {
        let at = core.scroll(host.clone(), id, -0.5, 5, 0).expect("a position");
        let now = core.select_extend(host.clone(), id, 5.05, at.top);
        assert!(now.is_some(), "lost at top {}", at.top);
        std::thread::sleep(Duration::from_millis(16));
    }
    core.scroll_settle(host.clone(), id);
    std::thread::sleep(Duration::from_millis(500));
    let selection = core.selection(host.clone(), id).expect("still selected");
    assert!(selection.start_row < row - 50, "{selection:?}");
}

#[test]
fn a_picture_from_the_phone_lands_in_the_prompt_as_its_path() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    core.attach(host.clone(), session.id.0, 60, 20);
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some()), "no screen");
    let picture: Vec<u8> = (0..1_500_000u32).map(|i| (i.wrapping_mul(2654435761) >> 11) as u8).collect();
    assert!(core.attach_image(host.clone(), session.id.0, picture.clone(), "jpg".into()), "{:?}", noted.notices.lock().unwrap());
    let kept = std::fs::read_dir(daemon.dirs.uploads_dir()).unwrap().next().unwrap().unwrap().path();
    assert_eq!(std::fs::read(&kept).unwrap(), picture);
    let name = kept.file_name().unwrap().to_string_lossy().into_owned();
    assert!(until(|| screen_text(&core, &host, session.id.0).contains(&name[..8])), "{}", screen_text(&core, &host, session.id.0));
}

#[test]
fn what_the_phone_logs_reaches_a_file_beside_the_daemons_log() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    core.init_logging();
    core.log("warn".into(), "attach: a line for the computer".into());
    core.pair(link_of(&desk)).expect("paired");
    let logs = daemon.dirs.daemon_log().parent().unwrap().to_path_buf();
    let reported = || {
        std::fs::read_dir(&logs).into_iter().flatten().flatten().any(|entry| {
            entry.file_name().to_string_lossy().starts_with("phone-")
                && std::fs::read_to_string(entry.path()).unwrap_or_default().contains("WARN molf::app: attach: a line for the computer")
        })
    };
    assert!(until(reported), "no phone log beside {}", logs.display());
}

fn plugin_run() -> String {
    format!("{}-chat", std::process::id())
}

fn plugin(daemon: &Daemon, session: &SessionInfo, route: &str, mut body: serde_json::Value) -> String {
    use std::io::{Read, Write};
    body["session"] = serde_json::json!(session.id.0);
    body["incarnation"] = serde_json::json!(session.incarnation);
    body["run"] = serde_json::json!(plugin_run());
    let body = body.to_string();
    let mut stream = std::os::unix::net::UnixStream::connect(daemon.dirs.chat_socket()).unwrap();
    write!(stream, "POST /{route} HTTP/1.1\r\nHost: molf\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer.split_once("\r\n\r\n").unwrap().1.to_string()
}

#[test]
fn the_phone_shows_an_agent_as_a_chat_answers_it_and_gives_it_back_to_the_terminal_in_the_background() {
    use molf_mobile::ChatEntry;
    use serde_json::json;

    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].state == HostState::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "agent");
    daemon.hub.agent_event(molf_agents::HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        run: plugin_run(),
        agent: molf_agents::Agent::Claude,
        signal: molf_agents::Signal::Started,
    });
    plugin(&daemon, &session, "start", json!({ "model": "opus", "items": [{ "kind": "user", "text": "earlier" }] }));
    let chat_flag = || {
        core.sessions(host.clone())
            .into_iter()
            .find(|s| s.id == session.id.0)
            .and_then(|s| s.agent)
            .is_some_and(|a| a.chat)
    };
    assert!(until(chat_flag), "the row says the agent can be a chat");

    let id = session.id.0;
    core.chat_open(host.clone(), id);
    let entries = || core.chat(host.clone(), id).map(|chat| chat.entries).unwrap_or_default();
    assert!(until(|| entries() == [ChatEntry::User { number: 0, text: "earlier".into() }]));
    assert_eq!(core.chat(host.clone(), id).unwrap().model.as_deref(), Some("opus"));
    plugin(&daemon, &session, "commands", json!({ "commands": [{ "name": "compact", "description": "Clear the history" }] }));
    assert!(until(|| core.chat_commands(host.clone(), id).iter().any(|c| c.name == "compact" && c.description == "Clear the history")));
    assert!(!noted.chats.lock().unwrap().is_empty());

    plugin(
        &daemon,
        &session,
        "items",
        json!({ "items": [
            { "kind": "tool", "id": "t1", "name": "Bash", "input": { "command": "cargo test" } },
            { "kind": "result", "id": "t1", "text": "ok", "error": false },
        ] }),
    );
    let tool = ChatEntry::Tool {
        number: 1,
        name: "Bash".into(),
        summary: "cargo test".into(),
        output: Some("ok".into()),
        failed: false,
    };
    assert!(until(|| entries().last() == Some(&tool)), "{:?}", entries());

    let ask = json!({ "id": "t2", "tool": "Bash", "input": { "command": "rm -rf target" } });
    let answered = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| plugin(&daemon, &session, "ask", ask.clone()));
        let question = || core.chat(host.clone(), id).and_then(|chat| chat.question);
        assert!(until(|| question().is_some_and(|q| q.summary == "rm -rf target")));
        core.chat_answer(host.clone(), id, "t2".into(), true);
        waiting.join().unwrap()
    });
    assert_eq!(answered, "allow");

    let order = std::thread::scope(|scope| {
        let polling = scope.spawn(|| plugin(&daemon, &session, "poll", json!({})));
        std::thread::sleep(Duration::from_millis(200));
        core.chat_send(host.clone(), id, "now the docs".into());
        polling.join().unwrap()
    });
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&order).unwrap(),
        json!({ "kind": "prompt", "text": "now the docs" })
    );

    core.background();
    std::thread::sleep(Duration::from_millis(300));
    let started = Instant::now();
    assert_eq!(plugin(&daemon, &session, "ask", json!({ "id": "t3", "tool": "Bash", "input": {} })), "ask");
    assert!(started.elapsed() < Duration::from_secs(2), "a pocketed phone held the agent's question");

    let told = noted.chats.lock().unwrap().len();
    core.foreground();
    assert!(until(|| noted.chats.lock().unwrap().len() > told), "the return attaches the chat again");
    let answered = std::thread::scope(|scope| {
        let waiting =
            scope.spawn(|| plugin(&daemon, &session, "ask", json!({ "id": "t4", "tool": "Bash", "input": {} })));
        let question = || core.chat(host.clone(), id).and_then(|chat| chat.question);
        assert!(until(|| question().is_some_and(|q| q.id == "t4")));
        core.chat_answer(host.clone(), id, "t4".into(), false);
        waiting.join().unwrap()
    });
    assert_eq!(answered, "deny");

    core.chat_close(host.clone(), id);
    assert!(core.chat(host.clone(), id).is_none());
    assert!(until(|| plugin(&daemon, &session, "ask", json!({ "id": "t5", "tool": "Bash", "input": {} })) == "ask"));
}
