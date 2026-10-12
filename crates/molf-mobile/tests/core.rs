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
use molf_mobile::{ComputerKind, ComputerReason, Core, Current, Listener, MemoryStorage, Notice, RunsOn, Stop};
use molf_platform::Dirs;
use molf_proto::*;

const WAIT: Duration = Duration::from_secs(15);

/// Whether `computer`'s daemon has voice input on, as the phone heard (V8).
fn voice(core: &Core, computer: &str) -> bool {
    core.computers().iter().any(|h| h.id == computer && h.voice)
}

struct Daemon {
    hub: molf_server::InProcess,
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
        format!(r#"{{ "net": {{ "enabled": true, "listen": ["127.0.0.1:{port}"] }}{extra} }}"#),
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
    let hub = molf_server::run_in_process(dirs.clone()).expect("daemon");
    assert!(until(|| !hub.net_addrs().is_empty()), "no listener");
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
    let (framed, hello) =
        molf_client::connect(&daemon.dirs.socket(), Encoding::MessagePack, molf_proto::ClientHello::window("desk"))
            .unwrap();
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

/// A dictation's end as told: the session, the text, whether it went in,
/// and what the person is told.
type Dictated = (u64, String, bool, Option<Notice>, Option<String>);

#[derive(Default)]
struct Noted {
    computers: Mutex<u32>,
    sessions: Mutex<Vec<String>>,
    screens: Mutex<Vec<u64>>,
    settings: Mutex<Vec<String>>,
    notices: Mutex<Vec<Notice>>,
    attention: Mutex<Vec<(u64, String, Option<molf_mobile::AgentDot>)>>,
    dictations: Mutex<Vec<Dictated>>,
}

impl Listener for Noted {
    fn computers_changed(&self) {
        *self.computers.lock().unwrap() += 1;
    }
    fn sessions_changed(&self, computer: String) {
        self.sessions.lock().unwrap().push(computer);
    }
    fn screen_changed(&self, _computer: String, session: u64) {
        self.screens.lock().unwrap().push(session);
    }
    fn settings_changed(&self, computer: String) {
        self.settings.lock().unwrap().push(computer);
    }
    fn notice(&self, _computer: String, notice: Notice) {
        self.notices.lock().unwrap().push(notice);
    }
    fn attention(&self, _computer: String, session: u64, name: String, state: molf_mobile::AgentDot) {
        self.attention.lock().unwrap().push((session, name, Some(state)));
    }
    fn attention_gone(&self, _computer: String, session: u64) {
        self.attention.lock().unwrap().push((session, String::new(), None));
    }
    fn dictation_done(
        &self,
        _computer: String,
        session: u64,
        text: String,
        delivered: bool,
        failure: Option<Notice>,
        daemon_on: Option<String>,
    ) {
        self.dictations.lock().unwrap().push((session, text, delivered, failure, daemon_on));
    }
}

fn phone(storage: Arc<MemoryStorage>) -> (Arc<Core>, Arc<Noted>) {
    let noted = Arc::new(Noted::default());
    let core = Core::new(storage, noted.clone(), "Pixel 8".into());
    core.start();
    (core, noted)
}

fn names(core: &Core, computer: &str) -> Vec<String> {
    core.sessions(computer.to_string()).into_iter().map(|s| s.name).collect()
}

#[test]
fn a_link_pairs_and_the_list_follows_the_daemon_live() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let storage = Arc::new(MemoryStorage::default());
    let (core, noted) = phone(storage.clone());
    assert!(core.computers().is_empty());
    assert!(core.fingerprint().is_none(), "an identity before the first pairing");

    let computer = core.pair(link_of(&desk)).expect("paired");
    assert_eq!(devices(&desk), 1);
    assert!(core.fingerprint().is_some());
    let computers = core.computers();
    assert_eq!(computers.len(), 1);
    assert_eq!(computers[0].id, computer);
    assert_eq!(computers[0].name, molf_platform::host::name());
    assert!(
        until(|| core.computers()[0].status.kind == ComputerKind::Connected),
        "not connected: {:?}",
        core.computers()
    );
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
        }),
        WAIT,
    ) {
        CallResult::Spawned { session } => session,
        other => panic!("spawn: {other:?}"),
    };
    assert!(until(|| names(&core, &computer) == vec!["from the desk".to_string()]), "{:?}", names(&core, &computer));
    assert_eq!(core.computers()[0].sessions, 1);
    assert!(matches!(
        desk.call_blocking(Call::Rename { session: session.id, name: Some("renamed".into()) }, WAIT),
        CallResult::Ok
    ));
    assert!(until(|| names(&core, &computer) == vec!["renamed".to_string()]));
    assert!(matches!(
        desk.call_blocking(Call::Kill { session: session.id, incarnation: session.incarnation, if_idle: false }, WAIT),
        CallResult::Ok
    ));
    assert!(until(|| names(&core, &computer).is_empty()));
    assert!(noted.sessions.lock().unwrap().iter().all(|h| *h == computer));
    assert!(*noted.computers.lock().unwrap() > 0);
}

#[test]
fn a_second_link_of_the_same_daemon_refreshes_addresses_without_pairing_again() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert_eq!(devices(&desk), 1);
    let again = link_of(&desk);
    // Another address in the link: what the phone keeps is the link's.
    let port = daemon.hub.net_addrs()[0].port();
    let doctored =
        again.replace(&format!("addr=127.0.0.1:{port}"), &format!("addr=127.0.0.2:{port}&addr=127.0.0.1:{port}"));
    assert_ne!(doctored, again);
    assert_eq!(core.pair(doctored).expect("known computer"), computer);
    assert_eq!(devices(&desk), 1, "the device was paired twice");
    assert_eq!(core.computers()[0].addrs.len(), 2, "{:?}", core.computers());
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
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
    assert!(core.computers().is_empty());
    assert_eq!(devices(&desk), 0);
    // That attempt closed the window; a fresh code pairs.
    assert!(core.pair(link_of(&desk)).is_ok());
    // Nobody at the address: unreachable, and nothing kept.
    let (other, _) = phone(Arc::new(MemoryStorage::default()));
    let dead = link_of(&desk).replace(&format!("127.0.0.1:{}", daemon.hub.net_addrs()[0].port()), "127.0.0.1:1");
    assert_eq!(other.pair(dead), Err(molf_mobile::CoreError::Unreachable));
    assert!(other.computers().is_empty());
}

#[test]
fn forgetting_ends_the_connection_and_the_daemon_still_knows_the_device() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    core.forget(computer.clone());
    assert!(core.computers().is_empty());
    assert!(core.sessions(computer).is_empty());
    assert_eq!(devices(&desk), 1, "Forget is the phone's alone");
}

#[test]
fn the_stored_state_brings_identity_and_computers_back() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let storage = Arc::new(MemoryStorage::default());
    let (core, _) = phone(storage.clone());
    let computer = core.pair(link_of(&desk)).expect("paired");
    let fingerprint = core.fingerprint().unwrap();
    core.set_current(Current::Computer { id: computer.clone() });
    core.stop();
    drop(core);

    let (again, _) = phone(MemoryStorage::with(storage.bytes().unwrap()));
    assert_eq!(again.fingerprint(), Some(fingerprint), "a new identity: a second device");
    assert_eq!(again.computers().len(), 1);
    assert_eq!(again.computers()[0].id, computer);
    assert_eq!(again.current(None), Some(Current::Computer { id: computer.clone() }), "the app opens on it (D149)");
    // And it logs in with the certificate alone: no pairing, one device.
    assert!(until(|| again.computers()[0].status.kind == ComputerKind::Connected), "{:?}", again.computers());
    assert_eq!(devices(&desk), 1);
}

#[test]
fn the_list_comes_back_by_itself_after_the_daemon_restarts() {
    let port = free_port();
    let daemon = start(port);
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));

    // Stopped on purpose: the phone sees it go and keeps trying.
    desk.send(Call::Shutdown);
    assert!(until(|| daemon.hub.has_left()));
    assert!(until(|| core.computers()[0].status.kind != ComputerKind::Connected));
    let temp = daemon._temp;
    drop(daemon.hub);
    std::thread::sleep(Duration::from_millis(500));

    // The same directories: the same key, the same devices, the same port.
    let daemon = start_in(temp, port);
    let (desk, _) = self::desk(&daemon);
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected), "{:?}", core.computers());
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
        }),
        WAIT,
    );
    assert!(matches!(spawned, CallResult::Spawned { .. }));
    assert!(until(|| names(&core, &computer) == vec!["after".to_string()]), "{:?}", names(&core, &computer));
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
        }),
        WAIT,
    ) {
        CallResult::Spawned { session } => session,
        other => panic!("spawn: {other:?}"),
    }
}

/// The daemon's viewport as the phone holds it, without the rows around it.
fn screen_text(core: &Core, computer: &str, session: u64) -> String {
    core.screen(computer.to_string(), session)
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
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &computer).is_empty()));

    // The extra key rows came with the connection (MB6).
    assert!(until(|| noted.settings.lock().unwrap().contains(&computer)));
    assert_eq!(core.extra_keys(computer.clone())[0].keys[0].key, "ESC");
    assert!(!voice(&core, &computer), "voice is off until daemon.json says (V8)");

    core.attach(computer.clone(), session.id.0, 40, 12);
    assert!(until(|| core.screen(computer.clone(), session.id.0).is_some()), "no screen");
    let screen = core.screen(computer.clone(), session.id.0).unwrap();
    assert_eq!((screen.cols, screen.scroll_len), (40, 12), "the phone's size");
    assert!(until(|| size_of(&daemon, session.id) == (40, 12)));

    // Typed from the phone: the echo is on the phone's screen.
    core.text(computer.clone(), session.id.0, "echo from-the-phone".into());
    core.key(computer.clone(), session.id.0, "enter".into(), 0, None);
    assert!(
        until(|| screen_text(&core, &computer, session.id.0).contains("from-the-phone")),
        "{}",
        screen_text(&core, &computer, session.id.0)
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
    core.resize(computer.clone(), session.id.0, 60, 20);
    assert!(until(|| size_of(&daemon, session.id) == (60, 20)));
    assert!(until(|| core.screen(computer.clone(), session.id.0).is_some_and(|s| s.cols == 60)));

    // A paste is one piece; the shell's bracketed paste keeps the text in
    // the line until Enter, as the phone's text line sends it (MB6).
    core.paste(computer.clone(), session.id.0, "echo pasted-whole".into());
    core.key(computer.clone(), session.id.0, "enter".into(), 0, None);
    assert!(until(|| screen_text(&core, &computer, session.id.0).contains("\npasted-whole\n")));

    // A swipe moves the picture at once, by a fraction of a row, over the
    // rows the phone holds above its screen; the daemon's viewport follows
    // to the whole row, and the scrollbar says it is off the bottom.
    core.paste(computer.clone(), session.id.0, "seq 1 100; echo seq-done".into());
    core.key(computer.clone(), session.id.0, "enter".into(), 0, None);
    assert!(
        until(|| screen_text(&core, &computer, session.id.0).contains("\nseq-done\n")),
        "phone:\n{}\n--- daemon:\n{}",
        screen_text(&core, &computer, session.id.0),
        daemon_text(&desk, session.id)
    );
    let before = core.screen(computer.clone(), session.id.0).unwrap();
    // Attached at 12 rows and resized to 20: the rows above are the new
    // screen's worth, not the first one's.
    assert_eq!(before.first_row + 20, before.scroll_offset, "a screen's worth of rows above it");
    let moved = core.scroll(computer.clone(), session.id.0, -0.5, 0, 0).expect("a position");
    assert_eq!((moved.top, moved.fraction), (before.scroll_offset - 1, 0.5), "half a row, at once");
    core.scroll(computer.clone(), session.id.0, -9.5, 0, 0);
    let rest = core.scroll_settle(computer.clone(), session.id.0).expect("a position");
    assert_eq!((rest.top, rest.fraction), (before.scroll_offset - 10, 0.0));
    assert!(
        until(|| {
            core.screen(computer.clone(), session.id.0)
                .is_some_and(|s| s.scroll_offset + s.scroll_len < s.scroll_total && !s.mouse)
                && !screen_text(&core, &computer, session.id.0).contains("seq-done")
                && screen_text(&core, &computer, session.id.0).contains("\n90\n")
        }),
        "{}",
        screen_text(&core, &computer, session.id.0)
    );

    // A program with the mouse (D107): the swipe is its wheel, pressed
    // once a row over the finger's cell, and the viewport stays put.
    core.paste(computer.clone(), session.id.0, "printf '\\033[?1000h\\033[?1006h'; cat -v".into());
    core.key(computer.clone(), session.id.0, "enter".into(), 0, None);
    assert!(until(|| core.screen(computer.clone(), session.id.0).is_some_and(|s| s.mouse)), "mouse mode not seen");
    core.scroll(computer.clone(), session.id.0, -1.5, 3, 2);
    core.scroll(computer.clone(), session.id.0, -0.5, 3, 2);
    core.scroll(computer.clone(), session.id.0, 1.0, 3, 2);
    assert!(
        until(|| screen_text(&core, &computer, session.id.0).contains("^[[<64;4;3M^[[<64;4;3M^[[<65;4;3M")),
        "{}",
        screen_text(&core, &computer, session.id.0)
    );
    core.key(computer.clone(), session.id.0, "c".into(), 2, Some("c".into()));
    // Ended, the mouse off and a line from the desk: the phone sees it.
    // Typed only once `^C` is through — over another connection, and the
    // terminal throws away whatever input was waiting when it took it.
    assert!(until(|| screen_text(&core, &computer, session.id.0).contains("^C")));
    desk.input(
        session.id,
        session.incarnation,
        InputEvent::Text { text: "printf '\\033[?1000l'; echo after-cat-v\n".into() },
    );
    assert!(
        until(|| screen_text(&core, &computer, session.id.0).contains("after-cat-v")),
        "{}",
        screen_text(&core, &computer, session.id.0)
    );
    core.mark_seen(computer.clone(), session.id.0);

    // Detached: no more screens; a wrong session is a notice, not a crash.
    core.detach(computer.clone(), session.id.0);
    assert!(core.screen(computer.clone(), session.id.0).is_none());
    core.attach(computer.clone(), 12345, 40, 12);
    assert!(until(|| noted.notices.lock().unwrap().contains(&Notice::NoSuchSession)));
}

/// DM13: a new daemon has none of the old sessions. The phone connects to
/// it by itself, and the session it showed is gone from its list and its
/// screen (a showing that survives a reconnect: the network change below).
#[test]
fn a_new_daemon_takes_the_shown_session_away() {
    let port = free_port();
    let daemon = start(port);
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &computer).is_empty()));
    core.attach(computer.clone(), session.id.0, 40, 12);
    assert!(until(|| core.screen(computer.clone(), session.id.0).is_some()));

    desk.send(Call::Shutdown);
    assert!(until(|| daemon.hub.has_left()));
    let temp = daemon._temp;
    drop(daemon.hub);
    std::thread::sleep(Duration::from_millis(500));
    let daemon = start_in(temp, port);
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    assert!(until(|| core.sessions(computer.clone()).iter().all(|s| s.id != session.id.0)));
    assert!(!daemon.hub.has_session(session.id));
}

#[test]
fn the_phone_starts_names_pins_and_stops_sessions() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));

    // A new shell in the daemon's home, at the phone's size: the desk
    // sees it too. The phone shows it from `~`, the daemon's.
    assert_eq!(core.spawn_targets(), vec![computer.clone()], "a new session can open there (S5)");
    let id = core.spawn(computer.clone(), 40, 12).expect("spawned");
    assert!(until(|| daemon.hub.has_session(SessionId(id))));
    assert!(until(|| core.sessions(computer.clone()).iter().any(|s| s.id == id && s.cwd == "~")));
    assert_eq!(size_of(&daemon, SessionId(id)), (40, 12));

    core.rename(computer.clone(), id, Some("from the phone".into()));
    assert!(until(|| names(&core, &computer).contains(&"from the phone".to_string())));
    core.rename(computer.clone(), id, None);
    assert!(until(|| !names(&core, &computer).contains(&"from the phone".to_string())));

    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let other = spawn(&desk, &folder, "other");
    assert!(until(|| core.sessions(computer.clone()).len() == 2));
    // Outside the home, the folder is shown whole.
    let home = std::fs::canonicalize(std::env::var("HOME").unwrap()).unwrap();
    if !other.cwd.as_path().starts_with(&home) {
        let shown = core.sessions(computer.clone()).into_iter().find(|s| s.id == other.id.0).unwrap().cwd;
        assert_eq!(shown, other.cwd.display());
    }
    core.set_pinned(computer.clone(), other.id.0, true);
    assert!(until(|| core.sessions(computer.clone()).first().is_some_and(|s| s.id == other.id.0 && s.pinned)));
    core.set_pinned(computer.clone(), other.id.0, false);
    assert!(until(|| core.sessions(computer.clone()).first().is_some_and(|s| s.id == other.id.0 && !s.pinned)));
    // Dragged to the end: the order is the phone's (D210).
    core.reorder(computer.clone(), other.id.0, 1, false);
    assert!(until(|| core.sessions(computer.clone()).last().is_some_and(|s| s.id == other.id.0 && !s.pinned)));

    // A shell at its prompt goes without a question (S2), and Stop names
    // the process the row showed.
    let Some(Stop::Kill { incarnation }) = core.stop_of(computer.clone(), id) else { panic!("a shell is asked about") };
    core.stop_session(computer.clone(), id, incarnation);
    assert!(until(|| !daemon.hub.has_session(SessionId(id))));
    assert!(until(|| core.sessions(computer.clone()).len() == 1));
    assert_eq!(core.stop_of(computer.clone(), id), None, "gone: nothing to stop");
    // A rename of a session that is gone says that, not that the
    // terminal did not take some input.
    core.rename(computer.clone(), id, Some("gone".into()));
    assert!(until(|| noted.notices.lock().unwrap().contains(&Notice::NoSuchSession)));
}

/// D244: a pin needs the daemon. While the computer is not connected, neither
/// the menu's Pin nor a drag across the line moves the row: the flag could
/// not be told, and the next list would put it back with the row moved.
#[test]
fn a_pin_waits_for_the_computer() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let (one, two) = (spawn(&desk, &folder, "one"), spawn(&desk, &folder, "two"));
    assert!(until(|| core.sessions(computer.clone()).len() == 2));
    desk.send(Call::Shutdown);
    assert!(until(|| core.computers()[0].status.kind != ComputerKind::Connected));
    let before = core.sessions(computer.clone());
    assert_eq!(before.len(), 2, "the rows stay while the computer is away");
    assert!(core.spawn_targets().is_empty(), "nothing opens on a computer away (S5)");

    core.set_pinned(computer.clone(), two.id.0, true);
    core.reorder(computer.clone(), two.id.0, 0, true);
    let after = core.sessions(computer.clone());
    assert_eq!(
        after.iter().map(|s| (s.id, s.pinned)).collect::<Vec<_>>(),
        before.iter().map(|s| (s.id, s.pinned)).collect::<Vec<_>>()
    );
    // Within its own side the order is the phone's alone, and moves.
    core.reorder(computer.clone(), two.id.0, 0, false);
    assert_eq!(core.sessions(computer.clone())[0].id, two.id.0);
    let _ = one;
}

#[test]
fn the_background_detaches_showings_and_the_return_attaches_them_again() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &computer).is_empty()));
    core.attach(computer.clone(), session.id.0, 40, 12);
    assert!(until(|| core.screen(computer.clone(), session.id.0).is_some()));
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
    assert_eq!(core.computers()[0].status.kind, ComputerKind::Connected, "closed before the grace");
    let _ = before;

    // Back: the showing is attached again and shows what was printed.
    core.foreground();
    assert!(
        until(|| screen_text(&core, &computer, session.id.0).contains("while-away")),
        "{}",
        screen_text(&core, &computer, session.id.0)
    );
    assert_eq!(core.computers()[0].status.kind, ComputerKind::Connected);
}

#[test]
fn a_network_change_remakes_the_connection_at_once() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &computer).is_empty()));
    core.attach(computer.clone(), session.id.0, 40, 12);
    assert!(until(|| core.screen(computer.clone(), session.id.0).is_some()));
    let devices_before = devices(&desk);
    core.network_changed();
    assert!(until(|| core.computers()[0].status.reason == ComputerReason::Connecting
        || core.computers()[0].status.kind == ComputerKind::Connected));
    // Connected again with the same certificate, the showing whole.
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    assert!(until(|| core.screen(computer.clone(), session.id.0).is_some_and(|s| s.generation > 0)));
    assert_eq!(devices(&desk), devices_before);
    assert!(until(|| {
        desk.input(session.id, session.incarnation, InputEvent::Text { text: "echo after-change\n".into() });
        screen_text(&core, &computer, session.id.0).contains("after-change")
    }));
}

#[test]
fn an_agent_that_waits_is_news_once_and_taken_back_when_seen() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "agent");
    assert!(until(|| !names(&core, &computer).is_empty()));

    let event = |signal| molf_agents::HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        run: "r1".into(),
        agent: molf_agents::Agent::Claude,
        signal,
    };
    daemon.hub.agent_event(event(molf_agents::Signal::Started));
    daemon.hub.agent_event(event(molf_agents::Signal::Working));
    daemon.hub.agent_event(event(molf_agents::Signal::Waiting { what: "permission".into() }));
    assert!(until(|| noted
        .attention
        .lock()
        .unwrap()
        .iter()
        .any(|(s, _, k)| *s == session.id.0 && *k == Some(molf_mobile::AgentDot::Waiting))));
    let count = noted.attention.lock().unwrap().len();
    // The same state again: no second note.
    daemon.hub.agent_event(event(molf_agents::Signal::Waiting { what: "permission".into() }));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(noted.attention.lock().unwrap().len(), count);
    // Seen from the phone: the note is taken back.
    core.mark_seen(computer.clone(), session.id.0);
    assert!(until(|| noted.attention.lock().unwrap().iter().any(|(s, _, k)| *s == session.id.0 && k.is_none())));
    assert_eq!(core.computers()[0].waiting, 0);
}

#[test]
fn a_dictation_goes_to_the_daemons_service_and_says_why_it_cannot() {
    if std::env::var_os(molf_voice::API_KEY_VARIABLE).is_some() {
        eprintln!("skipped: GEMINI_API_KEY is set");
        return;
    }
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "dictate");
    assert!(until(|| !names(&core, &computer).is_empty()));

    // Off until daemon.json says so (V8), and the phone hears of it live.
    assert!(!voice(&core, &computer));
    let port = daemon.hub.net_addrs()[0].port();
    daemon_json_with(&daemon.dirs.config, port, r#", "voice": { "enabled": true }"#);
    assert!(until(|| voice(&core, &computer)), "voice was not switched on");

    core.dictation_start(computer.clone(), session.id.0);
    let loud: Vec<u8> = (0..16_000u32).flat_map(|i| ((i % 40) as i16 * 800 - 16_000).to_le_bytes()).collect();
    assert!(core.dictation_feed(vec![0; 3200]) < 0.01);
    assert!(core.dictation_feed(loud) > 0.3);
    assert!((core.dictation_seconds() - 1.1).abs() < 0.05, "{}", core.dictation_seconds());
    // Without a key the daemon says so instead of asking (V7); the call
    // itself reached the service's door.
    core.dictation_stop();
    let done = noted.dictations.lock().unwrap().clone();
    assert_eq!(done.len(), 1);
    assert_eq!((done[0].0, done[0].2, done[0].3), (session.id.0, false, Some(Notice::VoiceNoApiKey)));
    assert_eq!(done[0].4, None, "one computer: its daemon goes unnamed (D258)");

    // Discarded: nothing is sent, nothing is said.
    core.dictation_start(computer.clone(), session.id.0);
    core.dictation_feed(vec![0; 3200]);
    core.dictation_discard();
    core.dictation_stop();
    assert_eq!(noted.dictations.lock().unwrap().len(), 1);

    // Over the ceiling: what does not fit is dropped, the rest still goes.
    core.dictation_start(computer.clone(), session.id.0);
    core.dictation_feed(vec![0; molf_voice::MAX_AUDIO_BYTES]);
    core.dictation_feed(vec![0; 4]);
    assert!(core.dictation_seconds() * 32_000.0 <= molf_voice::MAX_AUDIO_BYTES as f32);
    core.dictation_stop();
    let done = noted.dictations.lock().unwrap().clone();
    assert_eq!(done.len(), 2);
    assert_ne!(done[1].3, Some(Notice::VoiceTooLong), "the ceiling was not kept");
}

/// Asks the core back from inside its callback, as the app does: Kotlin's
/// `computersChanged` reads `core.computers()` on the thread that told it.
#[derive(Default)]
struct Echo {
    core: std::sync::OnceLock<std::sync::Weak<Core>>,
}

impl Listener for Echo {
    fn computers_changed(&self) {
        if let Some(core) = self.core.get().and_then(std::sync::Weak::upgrade) {
            let _ = core.computers();
        }
    }
    fn sessions_changed(&self, _computer: String) {}
    fn screen_changed(&self, _computer: String, _session: u64) {}
    fn settings_changed(&self, _computer: String) {}
    fn notice(&self, _computer: String, _notice: Notice) {}
    fn attention(&self, _computer: String, _session: u64, _name: String, _state: molf_mobile::AgentDot) {}
    fn attention_gone(&self, _computer: String, _session: u64) {}
    fn dictation_done(
        &self,
        _computer: String,
        _session: u64,
        _text: String,
        _delivered: bool,
        _failure: Option<Notice>,
        _daemon_on: Option<String>,
    ) {
    }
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
    assert!(until(|| core.computers().iter().all(|h| h.status.kind == ComputerKind::Connected)));

    // One computer's connection is remade over and over, so its thread keeps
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

/// The interface asks `computers()` and `sessions()` from two computers' threads at
/// once: the two take the core's locks one after the other, never one under
/// the other, or the two threads wait for each other for good.
#[test]
fn computers_and_sessions_asked_at_once_never_wait_for_each_other() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let (done, finished) = channel();
    for side in 0..2 {
        let (core, computer, done) = (core.clone(), computer.clone(), done.clone());
        std::thread::spawn(move || {
            for _ in 0..5000 {
                if side == 0 {
                    core.computers();
                } else {
                    core.sessions(computer.clone());
                }
            }
            let _ = done.send(());
        });
    }
    for _ in 0..2 {
        assert!(finished.recv_timeout(Duration::from_secs(60)).is_ok(), "computers() and sessions() locked up");
    }
}

/// The absolute row the phone holds with this text in it, and the column
/// the text starts at.
fn find_row(core: &Core, computer: &str, session: u64, needle: &str) -> Option<(u64, u16)> {
    let screen = core.screen(computer.to_string(), session)?;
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
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &computer).is_empty()));
    let id = session.id.0;
    core.attach(computer.clone(), id, 20, 8);
    assert!(until(|| core.screen(computer.clone(), id).is_some_and(|s| s.cols == 20)));

    // A line of 41 characters on a screen of 20: three rows, one line.
    core.paste(computer.clone(), id, "printf 'first-%030d-last\\n' 7".into());
    core.key(computer.clone(), id, "enter".into(), 0, None);
    assert!(until(|| find_row(&core, &computer, id, "07-las").is_some()), "{}", screen_text(&core, &computer, id));
    let (first_row, _) = find_row(&core, &computer, id, "first-00").unwrap();
    // 20, 20 and the last `t`.
    let last_row = first_row + 2;

    // A long press on the start takes the word as far as the row goes; the
    // end handle carried to the end of the line takes the rest.
    let word = core.select_word(computer.clone(), id, 2.3, first_row).expect("a word");
    assert_eq!((word.start_row, word.start_col, word.end_row, word.end_col), (first_row, 0, first_row, 19));
    core.select_hold(computer.clone(), id, true);
    let held = core.select_extend(computer.clone(), id, 0.6, last_row).expect("grown");
    assert_eq!((held.end_row, held.end_col), (last_row, 0));
    assert_eq!(core.selection(computer.clone(), id), Some(held));
    assert_eq!(
        core.selection_text(computer.clone(), id, core.selection_take(computer.clone(), id).expect("a selection"))
            .as_deref(),
        Some("first-000000000000000000000000000007-last"),
        "the daemon joins the wrapped rows into the line they are"
    );

    assert_eq!(core.selection(computer.clone(), id), None, "copying ended it");

    // Typing ends a selection, as on the desk.
    core.select_word(computer.clone(), id, 2.3, first_row).expect("a word");
    core.text(computer.clone(), id, " ".into());
    assert_eq!(core.selection(computer.clone(), id), None);
    core.key(computer.clone(), id, "backspace".into(), 0, None);

    // History: the start is chosen while scrolled back, the end after
    // coming down, far from the rows the phone holds around its screen.
    core.paste(computer.clone(), id, "seq 1 60; echo seq-done".into());
    core.key(computer.clone(), id, "enter".into(), 0, None);
    assert!(
        until(|| screen_text(&core, &computer, id).contains("\nseq-done")),
        "{}",
        screen_text(&core, &computer, id)
    );
    for _ in 0..8 {
        core.scroll(computer.clone(), id, -8.0, 0, 0);
        std::thread::sleep(Duration::from_millis(100));
    }
    core.scroll_settle(computer.clone(), id);
    assert!(until(|| find_row(&core, &computer, id, "first-00").is_some()), "{}", screen_text(&core, &computer, id));
    let (three, _) = until_some(|| {
        let screen = core.screen(computer.clone(), id)?;
        screen.rows.iter().enumerate().find_map(|(index, row)| {
            let text: String = row.spans.iter().map(|sp| sp.text.as_str()).collect();
            (text.trim_end() == "3").then(|| (screen.first_row + index as u64, 0u16))
        })
    });
    core.select_word(computer.clone(), id, 0.2, three).expect("a word");
    for _ in 0..8 {
        core.scroll(computer.clone(), id, 8.0, 0, 0);
        std::thread::sleep(Duration::from_millis(100));
    }
    core.scroll_settle(computer.clone(), id);
    assert!(until(|| find_row(&core, &computer, id, "seq-done").is_some()));
    let (done, _) = find_row(&core, &computer, id, "seq-done").unwrap();
    assert!(core.screen(computer.clone(), id).unwrap().first_row > three, "row 3 is not held any more");
    core.select_hold(computer.clone(), id, true);
    core.select_extend(computer.clone(), id, 1.9, done - 1).expect("grown");
    let text = core
        .selection_text(computer.clone(), id, core.selection_take(computer.clone(), id).expect("a selection"))
        .expect("read by the daemon");
    let expected: Vec<String> = (3..=60).map(|n| n.to_string()).collect();
    assert_eq!(text, expected.join("\n"));

    // Output over a selected row takes the selection away: it would copy
    // other text than it shows. The prompt row is the one the next command
    // is typed on — from the desk here, which is not the phone's typing and
    // does not end a selection by itself.
    let (prompt, _) = find_row(&core, &computer, id, "seq-done").map(|(row, _)| (row + 3, 0)).unwrap();
    core.select_word(computer.clone(), id, 0.2, prompt).expect("a word");
    assert!(core.selection(computer.clone(), id).is_some());
    desk.input(session.id, session.incarnation, InputEvent::Text { text: "echo x".into() });
    assert!(
        until(|| core.selection(computer.clone(), id).is_none()),
        "a rewritten row drops it: row {prompt} {:?}\n{}",
        core.selection(computer.clone(), id),
        screen_text(&core, &computer, id)
    );

    // A selection on rows nobody writes to survives output below it; a
    // cleared history renumbers every row and drops it.
    core.key(computer.clone(), id, "enter".into(), 0, None);
    core.select_word(computer.clone(), id, 0.2, three + 20).expect("a word");
    core.paste(computer.clone(), id, "echo more".into());
    core.key(computer.clone(), id, "enter".into(), 0, None);
    assert!(until(|| screen_text(&core, &computer, id).contains("\nmore")));
    assert!(core.selection(computer.clone(), id).is_none(), "typing on the phone ended it");
    core.select_word(computer.clone(), id, 0.2, three + 20).expect("a word");
    desk.input(session.id, session.incarnation, InputEvent::Text { text: "echo again\r".into() });
    assert!(until(|| screen_text(&core, &computer, id).contains("\nagain")));
    assert!(core.selection(computer.clone(), id).is_some(), "output below it leaves it be");
    core.paste(computer.clone(), id, "clear".into());
    core.key(computer.clone(), id, "enter".into(), 0, None);
    assert!(until(|| core.selection(computer.clone(), id).is_none()), "a cleared history drops it");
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
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &computer).is_empty()));
    let id = session.id.0;
    core.attach(computer.clone(), id, 52, 20);
    assert!(until(|| core.screen(computer.clone(), id).is_some_and(|s| s.cols == 52)));
    core.paste(computer.clone(), id, "seq -f ::::::n%g 1 300".into());
    core.key(computer.clone(), id, "enter".into(), 0, None);
    assert!(until(|| find_row(&core, &computer, id, "n300").is_some()));
    let (row, _) = find_row(&core, &computer, id, "n300").unwrap();
    core.select_word(computer.clone(), id, 7.2, row).expect("a word");
    core.select_hold(computer.clone(), id, false);
    // What the view does each frame while the finger rests at the top.
    for _ in 0..200 {
        let at = core.scroll(computer.clone(), id, -0.5, 5, 0).expect("a position");
        let now = core.select_extend(computer.clone(), id, 5.05, at.top);
        assert!(now.is_some(), "lost at top {}", at.top);
        std::thread::sleep(Duration::from_millis(16));
    }
    core.scroll_settle(computer.clone(), id);
    std::thread::sleep(Duration::from_millis(500));
    let selection = core.selection(computer.clone(), id).expect("still selected");
    assert!(selection.start_row < row - 50, "{selection:?}");
}

/// D203: with two computers, the one that hears a dictation is the one
/// chosen under Runs on (D214); without a choice, the session's own when it
/// has voice on, else the first that has; and the choice is kept.
#[test]
fn a_dictation_is_heard_by_the_computer_chosen_for_it() {
    let (first, second) = (start(free_port()), start(free_port()));
    let ((desk1, _), (desk2, _)) = (desk(&first), desk(&second));
    let storage = Arc::new(MemoryStorage::default());
    let (core, noted) = phone(storage.clone());
    let one = core.pair(link_of(&desk1)).expect("paired");
    let two = core.pair(link_of(&desk2)).expect("paired");
    assert!(until(|| core.computers().iter().all(|h| h.status.kind == ComputerKind::Connected)));
    assert_eq!(core.dictation_computer(one.clone()), None, "nobody has voice on");
    assert!(core.all_stands(), "two computers: All computers is offered");

    let port = second.hub.net_addrs()[0].port();
    daemon_json_with(&second.dirs.config, port, r#", "voice": { "enabled": true }"#);
    assert!(until(|| voice(&core, &two)));
    assert_eq!(core.dictation_computer(one.clone()), Some(two.clone()), "the first that hears");
    assert_eq!(core.runs_on(), None, "one computer hears: nothing to choose (D255)");

    let port = first.hub.net_addrs()[0].port();
    daemon_json_with(&first.dirs.config, port, r#", "voice": { "enabled": true }"#);
    assert!(until(|| voice(&core, &one)));
    assert_eq!(core.dictation_computer(one.clone()), Some(one.clone()), "the session's own first");
    assert_eq!(core.runs_on(), Some(RunsOn::Automatic), "two hear: Runs on is there");

    core.set_voice_computer(Some(two.clone()));
    assert_eq!(core.dictation_computer(one.clone()), Some(two.clone()), "the chosen one");
    let name = core.computers().into_iter().find(|h| h.id == two).unwrap().name;
    assert_eq!(core.runs_on(), Some(RunsOn::There { name: name.clone() }));
    // What the hearer's daemon refuses names the hearer, not the session's
    // computer (D258).
    if std::env::var_os(molf_voice::API_KEY_VARIABLE).is_none() {
        let folder = first.dirs.state.parent().unwrap().to_path_buf();
        let session = spawn(&desk1, &folder, "dictate");
        assert!(until(|| !names(&core, &one).is_empty()));
        core.dictation_start(one.clone(), session.id.0);
        core.dictation_feed(vec![0; 3200]);
        core.dictation_stop();
        let done = noted.dictations.lock().unwrap().clone();
        assert_eq!((done[0].3, done[0].4.clone()), (Some(Notice::VoiceNoApiKey), Some(name)));
    }
    assert!(core.computers().iter().any(|h| h.id == two && h.voice_computer));
    drop(core);
    let (again, _) = phone(storage);
    assert!(again.computers().iter().any(|h| h.id == two && h.voice_computer), "the choice is kept");

    // The chosen computer forgotten: back to Automatic, and the session's
    // own computer hears again — not nobody, for ever.
    again.forget(two.clone());
    assert!(until(|| voice(&again, &one)));
    assert_eq!(again.dictation_computer(one.clone()), Some(one.clone()), "Automatic again");
    assert_eq!(again.runs_on(), None, "one computer left");
    assert!(!again.all_stands(), "one computer: no All computers");
}

/// D218: the computer's own name replaces the one it was paired under, live,
/// and stays for when it is away.
#[test]
fn a_renamed_computer_is_renamed_on_the_phone() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let storage = Arc::new(MemoryStorage::default());
    let (core, _) = phone(storage.clone());
    core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let edit = SettingEdit { path: vec!["name".into()], value: Some(serde_json::json!("studio")) };
    assert!(matches!(desk.call_blocking(Call::EditDaemonSettings { edits: vec![edit] }, WAIT), CallResult::Ok));
    assert!(until(|| core.computers()[0].name == "studio"), "{:?}", core.computers());
    let (again, _) = phone(storage);
    assert_eq!(again.computers()[0].name, "studio", "remembered");
}

/// D250: a phone the daemon revoked is told it is no longer paired there,
/// rather than "Can't reach", and is not knocked on again; Try again asks
/// once more and gets the same answer.
#[test]
fn a_revoked_phone_knows_it_is_no_longer_paired() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let fingerprint = core.fingerprint().unwrap();
    assert!(matches!(desk.call_blocking(Call::RevokeDevice { fingerprint }, WAIT), CallResult::Ok));
    assert!(until(|| core.computers()[0].status.reason == ComputerReason::NotPaired), "{:?}", core.computers());
    // D260: only the person can settle it, and by pairing anew.
    let status = core.computers()[0].status;
    assert_eq!(
        (status.kind, status.action),
        (ComputerKind::ActionNeeded, Some(molf_mobile::ComputerAction::PairAgain))
    );
    core.retry_computer(computer);
    std::thread::sleep(Duration::from_millis(300));
    assert!(until(|| core.computers()[0].status.reason == ComputerReason::NotPaired), "{:?}", core.computers());
}

/// D250: Pair again after a revocation is a pairing — the new link's
/// secret lets the phone in again, and the line is back.
#[test]
fn pair_again_lets_a_revoked_phone_back_in() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let computer = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected));
    let fingerprint = core.fingerprint().unwrap();
    assert!(matches!(desk.call_blocking(Call::RevokeDevice { fingerprint }, WAIT), CallResult::Ok));
    assert!(until(|| core.computers()[0].status.reason == ComputerReason::NotPaired), "{:?}", core.computers());
    assert_eq!(core.pair(link_of(&desk)).expect("paired again"), computer);
    assert_eq!(devices(&desk), 1);
    assert!(until(|| core.computers()[0].status.kind == ComputerKind::Connected), "{:?}", core.computers());
    assert_eq!(core.computers().len(), 1, "one computer, not two");
}

/// Storage that, while it writes, asks the core what it keeps from another
/// thread — as the interface's main thread asks `dictation_computer` while a
/// computer's thread writes — and notes whether the answer came in time. A
/// write is slow on purpose: a Keystore cipher and a file.
#[derive(Default)]
struct Asking {
    core: std::sync::OnceLock<std::sync::Weak<Core>>,
    answered: Mutex<Vec<bool>>,
    saved: Mutex<Option<Vec<u8>>>,
}

impl molf_mobile::Storage for Asking {
    fn load(&self) -> Result<Option<Vec<u8>>, molf_mobile::StorageError> {
        Ok(None)
    }
    fn save(&self, bytes: Vec<u8>) {
        if let Some(core) = self.core.get().and_then(std::sync::Weak::upgrade) {
            let (tell, told) = channel();
            std::thread::spawn(move || {
                let _ = core.current(None);
                let _ = tell.send(());
            });
            self.answered.lock().unwrap().push(told.recv_timeout(Duration::from_secs(2)).is_ok());
        }
        *self.saved.lock().unwrap() = Some(bytes);
    }
}

/// The blob is written with the state let go (api.rs, `Inner`): the
/// interface reading it does not wait for the Keystore.
#[test]
fn the_state_is_read_while_the_blob_is_written() {
    let storage = Arc::new(Asking::default());
    let core = Core::new(storage.clone(), Arc::new(Noted::default()), "Pixel 8".into());
    storage.core.set(Arc::downgrade(&core)).ok();
    core.set_current(Current::Computer { id: "a".into() });
    core.set_voice_computer(Some("a".into()));
    assert_eq!(*storage.answered.lock().unwrap(), vec![true, true]);
}

/// Many writers at once: whatever order they leave the lock in, the bytes
/// that stay are the last state's, never an older one's landing late.
#[test]
fn the_last_state_is_what_stays_written() {
    // Every name a writer chooses is a computer kept: what home shows is
    // read back as it was kept.
    let names = |t: u32| (0..200).map(move |i| format!("{t}-{i}"));
    let computers: Vec<serde_json::Value> = (0..8)
        .flat_map(names)
        .map(|name| serde_json::json!({ "fingerprint": name, "name": name, "addrs": [] }))
        .collect();
    let kept = serde_json::json!({ "version": 1, "hosts": computers });
    let storage = MemoryStorage::with(serde_json::to_vec(&kept).unwrap());
    let core = Core::new(storage.clone(), Arc::new(Noted::default()), "Pixel 8".into());
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let core = core.clone();
            std::thread::spawn(move || {
                for name in names(t) {
                    core.set_current(Current::Computer { id: name });
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    let kept = molf_mobile::Stored::load(MemoryStorage::with(storage.bytes().unwrap()).as_ref());
    assert_eq!(kept.current, core.current(None));
}
