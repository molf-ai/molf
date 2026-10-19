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
use molf_mobile::{Core, Current, HostKind, HostReason, Listener, MemoryStorage, Notice, RunsOn, Stop};
use molf_platform::Dirs;
use molf_proto::*;

const WAIT: Duration = Duration::from_secs(15);

/// Whether `host`'s daemon has voice input on, as the phone heard (V8).
fn voice(core: &Core, host: &str) -> bool {
    core.hosts().iter().any(|h| h.id == host && h.voice)
}

struct Daemon {
    hub: molf_server::InProcess,
    dirs: Dirs,
    _temp: tempfile::TempDir,
}

/// The network on, and `extra` — more members of the object — as written.
/// The tests type POSIX: `/bin/sh` on Unix, Git Bash's `sh` on Windows.
/// A user's prompt can wrap the command a test expects to find on one row.
fn daemon_json_with(config: &Path, port: u16, extra: &str) {
    daemon_json_terminal(config, port, &[], extra);
}

/// As [`daemon_json_with`], with members of `terminal` besides the shell.
fn daemon_json_terminal(config: &Path, port: u16, terminal: &[String], extra: &str) {
    std::fs::create_dir_all(config).unwrap();
    let mut terminal = terminal.to_vec();
    #[cfg(unix)]
    terminal.push(r#""shell": "/bin/sh""#.to_string());
    #[cfg(windows)]
    {
        let root =
            std::env::var_os("ProgramFiles").map_or_else(|| "C:\\Program Files".into(), std::path::PathBuf::from);
        let sh = root.join("Git").join("bin").join("sh.exe");
        assert!(sh.is_file(), "{} is missing: the tests need Git for Windows", sh.display());
        terminal.push(format!(r#""shell": {}"#, serde_json::to_string(&sh.to_string_lossy()).unwrap()));
    }
    let terminal =
        if terminal.is_empty() { String::new() } else { format!(r#", "terminal": {{ {} }}"#, terminal.join(", ")) };
    std::fs::write(
        config.join("daemon.json"),
        format!(r#"{{ "net": {{ "enabled": true, "listen": ["127.0.0.1:{port}"] }}{terminal}{extra} }}"#),
    )
    .unwrap();
}

/// A port nobody holds right now, so a restarted daemon can take the same
/// one and the phone finds it at the address it kept.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn start(port: u16) -> Daemon {
    // Under `/tmp`, where a unix socket path fits whatever `TMPDIR` says; on
    // Windows the profile's temporary directory is short enough.
    #[cfg(unix)]
    let temp = tempfile::Builder::new().prefix("molf-m").tempdir_in("/tmp").expect("temp dir");
    #[cfg(windows)]
    let temp = tempfile::Builder::new().prefix("molf-m").tempdir().expect("temp dir");
    start_in(temp, port)
}

fn start_in(temp: tempfile::TempDir, port: u16) -> Daemon {
    start_in_with(temp, port, &[])
}

/// As [`start_in`], with members of `terminal` in daemon.json.
fn start_in_with(temp: tempfile::TempDir, port: u16, terminal: &[String]) -> Daemon {
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    start_with_dirs(temp, dirs, port, terminal)
}

fn start_with_dirs(temp: tempfile::TempDir, dirs: Dirs, port: u16, terminal: &[String]) -> Daemon {
    #[cfg(windows)]
    tell_msys_on_failure();
    daemon_json_terminal(&dirs.config, port, terminal, "");
    let hub = molf_server::run_in_process(dirs.clone()).expect("daemon");
    assert!(until(|| !hub.net_addrs().is_empty()), "no listener");
    Daemon { hub, dirs, _temp: temp }
}

/// Git's bash on the stand died at start with `fatal error - add_item
/// ("\??\C:\Program Files\Git", "/", ...) failed, errno 1` when the boot's
/// first MSYS process came over ssh (the stand now starts one on the
/// desktop first): a failing test names every MSYS process alive, with its
/// session and parent, should anything like it come back.
#[cfg(windows)]
fn tell_msys_on_failure() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            default(info);
            let listed = std::process::Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-Command",
                    "Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -like '*\\Git\\*' } | \
                     ForEach-Object { '{0} session={1} parent={2} {3}' -f $_.ProcessId, $_.SessionId, \
                     $_.ParentProcessId, $_.CommandLine }",
                ])
                .output();
            if let Ok(listed) = listed {
                eprintln!("MSYS processes alive:\n{}", String::from_utf8_lossy(&listed.stdout));
            }
        }));
    });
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
    hosts: Mutex<u32>,
    sessions: Mutex<Vec<String>>,
    screens: Mutex<Vec<u64>>,
    chats: Mutex<Vec<u64>>,
    settings: Mutex<Vec<String>>,
    accounts: Mutex<Vec<String>>,
    notices: Mutex<Vec<Notice>>,
    attention: Mutex<Vec<(u64, String, Option<molf_mobile::AgentDot>)>>,
    dictations: Mutex<Vec<Dictated>>,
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
    fn chat_changed(&self, _host: String, session: u64) {
        self.chats.lock().unwrap().push(session);
    }
    fn settings_changed(&self, host: String) {
        self.settings.lock().unwrap().push(host);
    }
    fn accounts_changed(&self, host: String) {
        self.accounts.lock().unwrap().push(host);
    }
    fn notice(&self, _host: String, notice: Notice) {
        self.notices.lock().unwrap().push(notice);
    }
    fn attention(&self, _host: String, session: u64, name: String, state: molf_mobile::AgentDot) {
        self.attention.lock().unwrap().push((session, name, Some(state)));
    }
    fn attention_gone(&self, _host: String, session: u64) {
        self.attention.lock().unwrap().push((session, String::new(), None));
    }
    fn dictation_done(
        &self,
        _host: String,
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
    core.foreground();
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
    assert_eq!(hosts[0].name, molf_platform::system::hostname());
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected), "not connected: {:?}", core.hosts());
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
    let port = daemon.hub.net_addrs()[0].port();
    let doctored =
        again.replace(&format!("addr=127.0.0.1:{port}"), &format!("addr=127.0.0.2:{port}&addr=127.0.0.1:{port}"));
    assert_ne!(doctored, again);
    assert_eq!(core.pair(doctored).expect("known host"), host);
    assert_eq!(devices(&desk), 1, "the device was paired twice");
    assert_eq!(core.hosts()[0].addrs.len(), 2, "{:?}", core.hosts());
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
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
    let dead = link_of(&desk).replace(&format!("127.0.0.1:{}", daemon.hub.net_addrs()[0].port()), "127.0.0.1:1");
    assert_eq!(other.pair(dead), Err(molf_mobile::CoreError::Unreachable));
    assert!(other.hosts().is_empty());
}

#[test]
fn forgetting_ends_the_connection_and_the_daemon_still_knows_the_device() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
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
    core.set_current(Current::Host { id: host.clone() });
    drop(core);

    let (again, _) = phone(MemoryStorage::with(storage.bytes().unwrap()));
    assert_eq!(again.fingerprint(), Some(fingerprint), "a new identity: a second device");
    assert_eq!(again.hosts().len(), 1);
    assert_eq!(again.hosts()[0].id, host);
    assert_eq!(again.current(None), Some(Current::Host { id: host.clone() }), "the app opens on it (D149)");
    // And it logs in with the certificate alone: no pairing, one device.
    assert!(until(|| again.hosts()[0].status.kind == HostKind::Connected), "{:?}", again.hosts());
    assert_eq!(devices(&desk), 1);
}

#[test]
fn the_list_comes_back_by_itself_after_the_daemon_restarts() {
    let port = free_port();
    let daemon = start(port);
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));

    // Stopped on purpose: the phone sees it go and keeps trying.
    desk.send(Call::Shutdown);
    assert!(until(|| daemon.hub.has_left()));
    assert!(until(|| core.hosts()[0].status.kind != HostKind::Connected));
    let temp = daemon._temp;
    drop(daemon.hub);
    std::thread::sleep(Duration::from_millis(500));

    // The same directories: the same key, the same devices, the same port.
    let daemon = start_in(temp, port);
    let (desk, _) = self::desk(&daemon);
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected), "{:?}", core.hosts());
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let spawned = desk.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(&folder),
            program: None,
            args: Vec::new(),
            cols: 80,
            rows: 24,
            name: Some("after".into()),
        }),
        WAIT,
    );
    assert!(matches!(spawned, CallResult::Spawned { .. }));
    assert!(until(|| names(&core, &host) == vec!["after".to_string()]), "{:?}", names(&core, &host));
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
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));

    // The extra key rows came with the connection (MB6).
    assert!(until(|| noted.settings.lock().unwrap().contains(&host)));
    assert_eq!(core.extra_keys(host.clone())[0].keys[0].key, "ESC");
    assert!(!voice(&core, &host), "voice is off until daemon.json says (V8)");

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
    // Attached at 12 rows and resized to 20: the rows above are the new
    // screen's worth, not the first one's.
    assert_eq!(before.first_row + 20, before.scroll_offset, "a screen's worth of rows above it");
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
    core.paste(host.clone(), session.id.0, "printf '\\033[?1000h\\033[?1006h'; cat -v".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some_and(|s| s.mouse)), "mouse mode not seen");
    core.scroll(host.clone(), session.id.0, -1.5, 3, 2);
    core.scroll(host.clone(), session.id.0, -0.5, 3, 2);
    core.scroll(host.clone(), session.id.0, 1.0, 3, 2);
    // `cat -v` prints them once the line ends. Linux's tty shows them as
    // they come too (`echoctl`); Cygwin's console under ConPTY echoes no
    // mouse report (seen on the Windows stand), so the line is ended here.
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(
        until(|| screen_text(&core, &host, session.id.0).contains("^[[<64;4;3M^[[<64;4;3M^[[<65;4;3M")),
        "{}",
        screen_text(&core, &host, session.id.0)
    );
    let prompts = |text: &str| text.lines().filter(|line| line.starts_with('$')).count();
    let before = prompts(&screen_text(&core, &host, session.id.0));
    core.key(host.clone(), session.id.0, "c".into(), 2, Some("c".into()));
    // Ended, the mouse off and a line from the desk: the phone sees it.
    // Typed only once `^C` is through — over another connection, and the
    // terminal throws away whatever input was waiting when it took it.
    // Linux's tty shows `^C`; under ConPTY the shell's next prompt says it.
    assert!(until(|| {
        let text = screen_text(&core, &host, session.id.0);
        text.contains("^C") || prompts(&text) > before
    }));
    desk.input(
        session.id,
        session.incarnation,
        InputEvent::Text { text: "printf '\\033[?1000l'; echo after-cat-v\n".into() },
    );
    assert!(
        until(|| screen_text(&core, &host, session.id.0).contains("after-cat-v")),
        "{}",
        screen_text(&core, &host, session.id.0)
    );
    core.mark_seen(host.clone(), session.id.0);

    // Detached: no more screens; a wrong session is a notice, not a crash.
    core.detach(host.clone(), session.id.0);
    assert!(core.screen(host.clone(), session.id.0).is_none());
    core.attach(host.clone(), 12345, 40, 12);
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
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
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
    // Without the sessions kept (D296): with them, it would come back.
    let daemon = start_in_with(temp, port, &[r#""restore": false"#.to_string()]);
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    assert!(until(|| core.sessions(host.clone()).iter().all(|s| s.id != session.id.0)));
    assert!(!daemon.hub.has_session(session.id));
}

#[test]
fn the_phone_starts_names_pins_and_stops_sessions() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));

    // A new shell in the daemon's home, at the phone's size: the desk
    // sees it too. The phone shows it from `~`, the daemon's.
    assert_eq!(core.spawn_targets(), vec![host.clone()], "a new session can open there (S5)");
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
    let home = molf_platform::system::canonical(std::env::home_dir().unwrap()).unwrap();
    if !other.cwd.as_path().starts_with(&home) {
        let shown = core.sessions(host.clone()).into_iter().find(|s| s.id == other.id.0).unwrap().cwd;
        assert_eq!(shown, other.cwd.display());
    }
    core.set_pinned(host.clone(), other.id.0, true);
    assert!(until(|| core.sessions(host.clone()).first().is_some_and(|s| s.id == other.id.0 && s.pinned)));
    core.set_pinned(host.clone(), other.id.0, false);
    assert!(until(|| core.sessions(host.clone()).first().is_some_and(|s| s.id == other.id.0 && !s.pinned)));
    // Dragged to the end: the order is the phone's (D210).
    core.reorder(host.clone(), other.id.0, 1, false);
    assert!(until(|| core.sessions(host.clone()).last().is_some_and(|s| s.id == other.id.0 && !s.pinned)));

    // A shell at its prompt goes without a question (S2), and Stop names
    // the process the row showed.
    let Some(Stop::Kill { incarnation }) = core.stop_of(host.clone(), id) else { panic!("a shell is asked about") };
    core.stop_session(host.clone(), id, incarnation);
    assert!(until(|| !daemon.hub.has_session(SessionId(id))));
    assert!(until(|| core.sessions(host.clone()).len() == 1));
    assert_eq!(core.stop_of(host.clone(), id), None, "gone: nothing to stop");
    // A rename of a session that is gone says that, not that the
    // terminal did not take some input.
    core.rename(host.clone(), id, Some("gone".into()));
    assert!(until(|| noted.notices.lock().unwrap().contains(&Notice::NoSuchSession)));
}

/// D244: a pin needs the daemon. While the host is not connected, neither
/// the menu's Pin nor a drag across the line moves the row: the flag could
/// not be told, and the next list would put it back with the row moved.
#[test]
fn a_pin_waits_for_the_host() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let (one, two) = (spawn(&desk, &folder, "one"), spawn(&desk, &folder, "two"));
    assert!(until(|| core.sessions(host.clone()).len() == 2));
    desk.send(Call::Shutdown);
    assert!(until(|| core.hosts()[0].status.kind != HostKind::Connected));
    let before = core.sessions(host.clone());
    assert_eq!(before.len(), 2, "the rows stay while the host is away");
    assert!(core.spawn_targets().is_empty(), "nothing opens on a host away (S5)");

    core.set_pinned(host.clone(), two.id.0, true);
    core.reorder(host.clone(), two.id.0, 0, true);
    let after = core.sessions(host.clone());
    assert_eq!(
        after.iter().map(|s| (s.id, s.pinned)).collect::<Vec<_>>(),
        before.iter().map(|s| (s.id, s.pinned)).collect::<Vec<_>>()
    );
    // Within its own side the order is the phone's alone, and moves.
    core.reorder(host.clone(), two.id.0, 0, false);
    assert_eq!(core.sessions(host.clone())[0].id, two.id.0);
    let _ = one;
}

#[test]
fn the_background_detaches_showings_and_the_return_attaches_them_again() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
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
    assert_eq!(core.hosts()[0].status.kind, HostKind::Connected, "closed before the grace");
    let _ = before;

    // Back: the showing is attached again and shows what was printed.
    core.foreground();
    assert!(
        until(|| screen_text(&core, &host, session.id.0).contains("while-away")),
        "{}",
        screen_text(&core, &host, session.id.0)
    );
    assert_eq!(core.hosts()[0].status.kind, HostKind::Connected);
}

#[test]
fn a_network_change_remakes_the_connection_at_once() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    core.attach(host.clone(), session.id.0, 40, 12);
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some()));
    let devices_before = devices(&desk);
    core.network_changed();
    assert!(until(|| core.hosts()[0].status.reason == HostReason::Connecting
        || core.hosts()[0].status.kind == HostKind::Connected));
    // Connected again with the same certificate, the showing whole.
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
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
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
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
    core.mark_seen(host.clone(), session.id.0);
    assert!(until(|| noted.attention.lock().unwrap().iter().any(|(s, _, k)| *s == session.id.0 && k.is_none())));
    assert_eq!(core.hosts()[0].waiting, 0);
}

/// The phone's local notifications in the background (MB9, D338): for the
/// grace the connection stays, and with it the list, so an agent that asks
/// or finishes meanwhile is still news — the app is alive to post it.
#[test]
fn an_agent_that_asks_during_the_background_grace_is_still_news() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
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

    core.background();
    let noted_as = |dot| {
        let noted = noted.clone();
        move || noted.attention.lock().unwrap().iter().any(|(s, _, k)| *s == session.id.0 && *k == Some(dot))
    };
    daemon.hub.agent_event(event(molf_agents::Signal::Waiting { what: "Bash".into() }));
    assert!(until(noted_as(molf_mobile::AgentDot::Waiting)), "a question in the background was no news");
    daemon.hub.agent_event(event(molf_agents::Signal::Working));
    daemon.hub.agent_event(event(molf_agents::Signal::Done));
    assert!(until(noted_as(molf_mobile::AgentDot::Done)), "a finished turn in the background was no news");
    assert_eq!(core.hosts()[0].status.kind, HostKind::Connected, "closed before the grace");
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
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "dictate");
    assert!(until(|| !names(&core, &host).is_empty()));

    // Off until daemon.json says so (V8), and the phone hears of it live.
    assert!(!voice(&core, &host));
    let port = daemon.hub.net_addrs()[0].port();
    daemon_json_with(&daemon.dirs.config, port, r#", "voice": { "enabled": true }"#);
    assert!(until(|| voice(&core, &host)), "voice was not switched on");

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
    assert_eq!((done[0].0, done[0].2, done[0].3), (session.id.0, false, Some(Notice::VoiceNoApiKey)));
    assert_eq!(done[0].4, None, "one host: its daemon goes unnamed (D258)");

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
    assert_ne!(done[1].3, Some(Notice::VoiceTooLong), "the ceiling was not kept");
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
    fn chat_changed(&self, _host: String, _session: u64) {}
    fn settings_changed(&self, _host: String) {}
    fn accounts_changed(&self, _host: String) {}
    fn notice(&self, _host: String, _notice: Notice) {}
    fn attention(&self, _host: String, _session: u64, _name: String, _state: molf_mobile::AgentDot) {}
    fn attention_gone(&self, _host: String, _session: u64) {}
    fn dictation_done(
        &self,
        _host: String,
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
    core.foreground();
    core.pair(link_of(&desk_a)).expect("paired");
    let again = link_of(&desk_b);
    core.pair(again.clone()).expect("paired");
    assert!(until(|| core.hosts().iter().all(|h| h.status.kind == HostKind::Connected)));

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

/// The interface asks `hosts()` and `sessions()` from two hosts' threads at
/// once: the two take the core's locks one after the other, never one under
/// the other, or the two threads wait for each other for good.
#[test]
fn hosts_and_sessions_asked_at_once_never_wait_for_each_other() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let (done, finished) = channel();
    for side in 0..2 {
        let (core, host, done) = (core.clone(), host.clone(), done.clone());
        std::thread::spawn(move || {
            for _ in 0..5000 {
                if side == 0 {
                    core.hosts();
                } else {
                    core.sessions(host.clone());
                }
            }
            let _ = done.send(());
        });
    }
    for _ in 0..2 {
        assert!(finished.recv_timeout(Duration::from_secs(60)).is_ok(), "hosts() and sessions() locked up");
    }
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
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    let id = session.id.0;
    core.attach(host.clone(), id, 20, 8);
    assert!(until(|| core.screen(host.clone(), id).is_some_and(|s| s.cols == 20)));

    // Submit keeps setup commands and their Enter together (D291).
    // A line of 41 characters on a screen of 20: three rows, one line.
    core.submit(host.clone(), id, "printf 'first-%030d-last\\n' 7".into());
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
    core.submit(host.clone(), id, "seq 1 60; echo seq-done".into());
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
    // does not end a selection by itself.
    // Find the typed word without assuming the prompt's column width.
    desk.input(session.id, session.incarnation, InputEvent::Text { text: "echo x".into() });
    let mut typed = None;
    assert!(
        until(|| {
            typed = find_row(&core, &host, id, "echo x");
            typed.is_some()
        }),
        "typed command was not found on one row; phone screen:\n{}",
        screen_text(&core, &host, id)
    );
    let (prompt, at) = typed.unwrap();
    core.select_word(host.clone(), id, f32::from(at) + 0.2, prompt).expect("a word");
    assert!(core.selection(host.clone(), id).is_some());
    desk.input(session.id, session.incarnation, InputEvent::Text { text: "y".into() });
    assert!(
        until(|| core.selection(host.clone(), id).is_none()),
        "a rewritten row drops it: row {prompt} {:?}\n{}",
        core.selection(host.clone(), id),
        screen_text(&core, &host, id)
    );

    // A selection on rows nobody writes to survives output below it; a
    // cleared history renumbers every row and drops it.
    core.select_word(host.clone(), id, 0.2, three + 20).expect("a word");
    core.key(host.clone(), id, "enter".into(), 0, None);
    assert!(core.selection(host.clone(), id).is_none(), "typing on the phone ended it");
    // Immediate paste + Enter can echo ahead of the previous command's
    // prompt, leaving its output as "$ more" instead of a row of its own.
    core.submit(host.clone(), id, "echo more".into());
    assert!(
        until(|| screen_text(&core, &host, id).contains("\nmore")),
        "phone screen:\n{}\nnotices: {:?}",
        screen_text(&core, &host, id),
        noted.notices.lock().unwrap()
    );
    core.select_word(host.clone(), id, 0.2, three + 20).expect("a word");
    desk.input(session.id, session.incarnation, InputEvent::Text { text: "printf '\\nagain\\n'\r".into() });
    assert!(until(|| screen_text(&core, &host, id).contains("\nagain")), "{}", screen_text(&core, &host, id));
    assert!(core.selection(host.clone(), id).is_some(), "output below it leaves it be");
    // The desk clears history: phone input would drop the selection before
    // clear ran, so it could not prove that renumbered history drops it.
    assert!(matches!(
        desk.call_blocking(
            Call::Submit {
                session: session.id,
                incarnation: session.incarnation,
                text: "clear".into(),
                attachments: Vec::new(),
            },
            WAIT,
        ),
        CallResult::Ok
    ));
    assert!(
        until(|| core.selection(host.clone(), id).is_none()),
        "a cleared history drops it; phone screen:\n{}",
        screen_text(&core, &host, id)
    );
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
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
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

/// D203: with two hosts, the one that hears a dictation is the one
/// chosen under Runs on (D214); without a choice, the session's own when it
/// has voice on, else the first that has; and the choice is kept.
#[test]
fn a_dictation_is_heard_by_the_host_chosen_for_it() {
    let (first, second) = (start(free_port()), start(free_port()));
    let ((desk1, _), (desk2, _)) = (desk(&first), desk(&second));
    let storage = Arc::new(MemoryStorage::default());
    let (core, noted) = phone(storage.clone());
    let one = core.pair(link_of(&desk1)).expect("paired");
    let two = core.pair(link_of(&desk2)).expect("paired");
    assert!(until(|| core.hosts().iter().all(|h| h.status.kind == HostKind::Connected)));
    assert_eq!(core.dictation_host(one.clone()), None, "nobody has voice on");
    assert!(core.all_stands(), "two hosts: All hosts is offered");

    let port = second.hub.net_addrs()[0].port();
    daemon_json_with(&second.dirs.config, port, r#", "voice": { "enabled": true }"#);
    assert!(until(|| voice(&core, &two)));
    assert_eq!(core.dictation_host(one.clone()), Some(two.clone()), "the first that hears");
    assert_eq!(core.runs_on(), None, "one host hears: nothing to choose (D255)");

    let port = first.hub.net_addrs()[0].port();
    daemon_json_with(&first.dirs.config, port, r#", "voice": { "enabled": true }"#);
    assert!(until(|| voice(&core, &one)));
    assert_eq!(core.dictation_host(one.clone()), Some(one.clone()), "the session's own first");
    assert_eq!(core.runs_on(), Some(RunsOn::Automatic), "two hear: Runs on is there");

    core.set_voice_host(Some(two.clone()));
    assert_eq!(core.dictation_host(one.clone()), Some(two.clone()), "the chosen one");
    let name = core.hosts().into_iter().find(|h| h.id == two).unwrap().name;
    assert_eq!(core.runs_on(), Some(RunsOn::There { name: name.clone() }));
    // What the hearer's daemon refuses names the hearer, not the session's
    // host (D258).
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
    assert!(core.hosts().iter().any(|h| h.id == two && h.voice_host));
    drop(core);
    let (again, _) = phone(storage);
    assert!(again.hosts().iter().any(|h| h.id == two && h.voice_host), "the choice is kept");

    // The chosen host forgotten: back to Automatic, and the session's
    // own host hears again — not nobody, for ever.
    again.forget(two.clone());
    assert!(until(|| voice(&again, &one)));
    assert_eq!(again.dictation_host(one.clone()), Some(one.clone()), "Automatic again");
    assert_eq!(again.runs_on(), None, "one host left");
    assert!(!again.all_stands(), "one host: no All hosts");
}

/// D218: the host's own name replaces the one it was paired under, live,
/// and stays for when it is away.
#[test]
fn a_renamed_host_is_renamed_on_the_phone() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let storage = Arc::new(MemoryStorage::default());
    let (core, _) = phone(storage.clone());
    core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let edit = SettingEdit { path: vec!["name".into()], value: Some(serde_json::json!("studio")) };
    assert!(matches!(desk.call_blocking(Call::EditDaemonSettings { edits: vec![edit] }, WAIT), CallResult::Ok));
    assert!(until(|| core.hosts()[0].name == "studio"), "{:?}", core.hosts());
    let (again, _) = phone(storage);
    assert_eq!(again.hosts()[0].name, "studio", "remembered");
}

/// D250: a phone the daemon revoked is told it is no longer paired there,
/// rather than "Can't reach", and is not knocked on again; Try again asks
/// once more and gets the same answer.
#[test]
fn a_revoked_phone_knows_it_is_no_longer_paired() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let fingerprint = core.fingerprint().unwrap();
    assert!(matches!(desk.call_blocking(Call::RevokeDevice { fingerprint }, WAIT), CallResult::Ok));
    assert!(until(|| core.hosts()[0].status.reason == HostReason::NotPaired), "{:?}", core.hosts());
    // D260: only the person can settle it, and by pairing anew.
    let status = core.hosts()[0].status;
    assert_eq!((status.kind, status.action), (HostKind::ActionNeeded, Some(molf_mobile::HostAction::PairAgain)));
    core.retry_host(host);
    std::thread::sleep(Duration::from_millis(300));
    assert!(until(|| core.hosts()[0].status.reason == HostReason::NotPaired), "{:?}", core.hosts());
}

/// D250: Pair again after a revocation is a pairing — the new link's
/// secret lets the phone in again, and the line is back.
#[test]
fn pair_again_lets_a_revoked_phone_back_in() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let fingerprint = core.fingerprint().unwrap();
    assert!(matches!(desk.call_blocking(Call::RevokeDevice { fingerprint }, WAIT), CallResult::Ok));
    assert!(until(|| core.hosts()[0].status.reason == HostReason::NotPaired), "{:?}", core.hosts());
    assert_eq!(core.pair(link_of(&desk)).expect("paired again"), host);
    assert_eq!(devices(&desk), 1);
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected), "{:?}", core.hosts());
    assert_eq!(core.hosts().len(), 1, "one host, not two");
}

/// Storage that, while it writes, asks the core what it keeps from another
/// thread — as the interface's main thread asks `dictation_host` while a
/// host's thread writes — and notes whether the answer came in time. A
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
    core.set_current(Current::Host { id: "a".into() });
    core.set_voice_host(Some("a".into()));
    assert_eq!(*storage.answered.lock().unwrap(), vec![true, true]);
}

/// Many writers at once: whatever order they leave the lock in, the bytes
/// that stay are the last state's, never an older one's landing late.
#[test]
fn the_last_state_is_what_stays_written() {
    // Every name a writer chooses is a host kept: what home shows is
    // read back as it was kept.
    let names = |t: u32| (0..200).map(move |i| format!("{t}-{i}"));
    let hosts: Vec<serde_json::Value> = (0..8)
        .flat_map(names)
        .map(|name| serde_json::json!({ "fingerprint": name, "name": name, "addrs": [] }))
        .collect();
    let kept = serde_json::json!({ "version": 1, "hosts": hosts });
    let storage = MemoryStorage::with(serde_json::to_vec(&kept).unwrap());
    let core = Core::new(storage.clone(), Arc::new(Noted::default()), "Pixel 8".into());
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let core = core.clone();
            std::thread::spawn(move || {
                for name in names(t) {
                    core.set_current(Current::Host { id: name });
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

/// A daemon on another machine — the Windows stand's, through the port QEMU
/// forwards (`cargo xtask windows-live phone`): the link its `molf --pair`
/// printed, its address replaced with the forward. With the firewall's
/// rule missing the pairing never gets through; with it, the phone pairs,
/// opens a terminal there and sees what it typed come back.
#[test]
#[ignore = "run by `cargo xtask windows-live phone`, against the stand"]
fn a_phone_pairs_with_a_daemon_on_another_machine() {
    let link = std::env::var("MOLF_TEST_PAIR_LINK").expect("MOLF_TEST_PAIR_LINK");
    let refused = std::env::var("MOLF_TEST_EXPECT_REFUSED").is_ok_and(|value| value == "1");
    let (core, _noted) = phone(Arc::new(MemoryStorage::default()));
    let paired = core.pair(link);
    if refused {
        assert!(paired.is_err(), "paired through a firewall that has no rule for the daemon");
        return;
    }
    let host = paired.expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected), "not connected");
    let id = core.spawn(host.clone(), 80, 24).expect("a session there");
    core.attach(host.clone(), id, 80, 24);
    let mark = format!("phone-{}", std::process::id());
    core.text(host.clone(), id, format!("echo {mark}\r"));
    assert!(
        until(|| screen_text(&core, &host, id).contains(&format!("\n{mark}"))),
        "{}",
        screen_text(&core, &host, id)
    );
}

/// The phone paints a screen in its own theme, Tokyo Night (D335), whatever
/// the desk told the daemon of its own (T11, D283): the red of the program
/// is the phone's red, the background the phone's.
#[test]
fn the_phone_paints_a_screen_in_its_own_theme() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let light = molf_proto::Theme { fg: 0x101010, bg: 0xfafafa, ansi: [0x777777; 16] };
    let _ = desk.call_blocking(Call::SetTheme(light), WAIT);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    core.attach(host.clone(), session.id.0, 40, 12);
    core.text(host.clone(), session.id.0, r"printf '\033[31mre''d\033[0m\n'".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    let red = || {
        let screen = core.screen(host.clone(), session.id.0)?;
        let span = screen.rows.iter().flat_map(|r| r.spans.iter()).find(|s| s.text.starts_with("red"))?.clone();
        Some((span.fg, screen.fg, screen.bg))
    };
    assert!(until(|| red().is_some()), "{}", screen_text(&core, &host, session.id.0));
    assert_eq!(red(), Some((Some(0xf7768e), 0xc0caf5, 0x1a1b26)));
}

/// D292, D293 from the phone: the conversation as rows, a message shown at
/// once and sent whole, a permission answered — against a daemon whose
/// agent's hooks are handed in and whose "agent" is `cat -v`.
#[cfg(unix)]
#[test]
fn the_phone_shows_an_agent_as_a_chat_and_writes_to_it() {
    use molf_mobile::{ChatRow, ChatSendState};
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = match desk.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(&folder),
            program: Some("/bin/sh".into()),
            args: vec!["-c".into(), "stty raw -echo; printf '\\033[?2004hready>'; exec cat -v".into()],
            cols: 80,
            rows: 24,
            name: Some("agent".into()),
        }),
        WAIT,
    ) {
        CallResult::Spawned { session } => session,
        other => panic!("spawn: {other:?}"),
    };
    assert!(until(|| !names(&core, &host).is_empty()));
    let said = |text: &str| {
        serde_json::json!({ "type": "user", "uuid": text, "message": { "role": "user", "content": text } }).to_string()
            + "\n"
    };
    let transcript = folder.join("conversation.jsonl");
    std::fs::write(&transcript, said("an earlier message")).unwrap();
    let event = |signal| molf_agents::HookEvent {
        session: session.id.0,
        incarnation: session.incarnation,
        run: "r1".into(),
        agent: molf_agents::Agent::Claude,
        signal,
    };
    daemon.hub.agent_event(event(molf_agents::Signal::Started));
    daemon
        .hub
        .agent_event(event(molf_agents::Signal::Conversation { id: "c1".into(), transcript: transcript.clone() }));

    let (h, s) = (host.clone(), session.id.0);
    let chat = || core.chat(h.clone(), s);
    assert!(chat().is_none(), "nothing before it is attached");
    core.chat_attach(host.clone(), session.id.0);
    assert!(until(|| chat().is_some_and(|c| c.loaded && !c.rows.is_empty())), "{:?}", chat());
    assert_eq!(chat().unwrap().rows, vec![ChatRow::User { number: 0, text: "an earlier message".into(), images: 0 }]);
    assert!(noted.chats.lock().unwrap().contains(&session.id.0));

    // Sent from the phone: pending at once, delivered as one paste and its
    // Enter, gone when the transcript has it.
    let id = core.chat_send(host.clone(), session.id.0, "fix the build".into()).expect("attached");
    assert_eq!(chat().unwrap().pending[0].id, id);
    assert!(until(|| chat().unwrap().pending.first().is_some_and(|p| p.state == ChatSendState::Delivered)));
    assert!(
        until(|| daemon_text(&desk, session.id).contains("^[[200~fix the build^[[201~^M")),
        "{}",
        daemon_text(&desk, session.id)
    );
    let mut file = std::fs::OpenOptions::new().append(true).open(&transcript).unwrap();
    std::io::Write::write_all(&mut file, said("fix the build").as_bytes()).unwrap();
    assert!(until(|| chat().unwrap().pending.is_empty() && chat().unwrap().rows.len() == 2), "{:?}", chat());

    // D360, D362: a background task's news is a note, not the person's
    // message; the effort a turn's hook says comes along.
    let task = serde_json::json!({
        "type": "user", "uuid": "n1", "origin": { "kind": "task-notification" },
        "message": { "role": "user", "content":
            "<task-notification><status>completed</status><summary>Tests passed</summary><result>42 passed</result></task-notification>" }
    })
    .to_string()
        + "\n";
    std::io::Write::write_all(&mut file, task.as_bytes()).unwrap();
    daemon.hub.agent_event(event(molf_agents::Signal::Effort { level: "high".into() }));
    assert!(
        until(|| chat().unwrap().rows.len() == 3 && chat().unwrap().effort.as_deref() == Some("high")),
        "{:?}",
        chat()
    );
    assert_eq!(
        chat().unwrap().rows[2],
        ChatRow::Note {
            number: 2,
            kind: molf_mobile::ChatNote::TaskDone,
            text: "Tests passed".into(),
            detail: "42 passed".into()
        }
    );

    // A permission question, answered from the phone: Enter into the pty.
    daemon.hub.agent_event(event(molf_agents::Signal::Waiting { what: "Bash".into() }));
    daemon.hub.agent_event(event(molf_agents::Signal::Asked {
        tool: "Bash".into(),
        input: serde_json::json!({ "command": "cargo test" }),
    }));
    assert!(until(|| chat().unwrap().question.is_some()));
    let question = chat().unwrap().question.unwrap();
    assert_eq!((question.tool.as_str(), question.summary.as_str(), question.answerable), ("Bash", "cargo test", true));
    let refused = core.chat_send(host.clone(), session.id.0, "while it asks".into()).unwrap();
    assert!(until(|| chat().unwrap().pending.iter().any(|p| p.id == refused && p.state == ChatSendState::Refused)));
    core.chat_forget(host.clone(), session.id.0, refused);
    core.chat_answer(host.clone(), session.id.0, question.id, true);
    assert!(until(|| chat().unwrap().question.is_none()));
    assert!(until(|| daemon_text(&desk, session.id).contains("^M^M")), "{}", daemon_text(&desk, session.id));
    assert!(chat().unwrap().pending.is_empty());

    // The terminal's text line, sent whole as well.
    core.submit(host.clone(), session.id.0, "from the line".into());
    assert!(until(|| daemon_text(&desk, session.id).contains("from the line^[[201~^M")));

    core.chat_detach(host.clone(), session.id.0);
    assert!(chat().is_none());
}

/// D364, D365 from the phone: a picture uploaded to the session's host,
/// then a message with it — its path pasted alone where it stands, and the
/// message going on once the "agent" (Claude Code's paste in small: a
/// picture's path becomes `[Image #N]`) has drawn it.
#[cfg(unix)]
#[test]
fn the_phone_sends_a_picture_with_a_message() {
    use molf_mobile::{ChatPicture, ChatUpload};
    const CLAUDE_LIKE: &str = r#"
        system('stty raw -echo'); $| = 1; print "\e[?2004hready>"; my ($buf, $n) = ('', 0);
        while (sysread(STDIN, my $c, 1)) {
            if ($buf eq '' && $c ne "\e") { print($c eq "\r" ? '<enter>' : $c); next; }
            $buf .= $c; next unless $buf =~ /\e\[201~\z/;
            my ($paste) = $buf =~ /\A\e\[200~(.*)\e\[201~\z/s; $buf = '';
            if ($paste =~ m{\A/\S+\.png\z}) { $n++; print "[Image #$n]"; } else { print $paste; }
        }
    "#;
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let session = match desk.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(daemon.dirs.state.parent().unwrap()),
            program: Some("perl".into()),
            args: vec!["-e".into(), CLAUDE_LIKE.into()],
            cols: 80,
            rows: 24,
            name: Some("agent".into()),
        }),
        WAIT,
    ) {
        CallResult::Spawned { session } => session,
        other => panic!("spawn: {other:?}"),
    };
    assert!(until(|| !names(&core, &host).is_empty()));
    assert!(until(|| daemon_text(&desk, session.id).contains("ready>")));
    core.chat_attach(host.clone(), session.id.0);

    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    let ChatUpload::Uploaded { path } = core.chat_upload(host.clone(), session.id.0, "photo.png".into(), png.clone())
    else {
        panic!("not uploaded")
    };
    assert_eq!(std::fs::read(&path).unwrap(), png, "on the host, whole");
    let too_big = vec![0; molf_proto::UPLOAD_MAX as usize + 1];
    assert_eq!(core.chat_upload(host.clone(), session.id.0, "big.png".into(), too_big), ChatUpload::TooLarge);

    let pictures = vec![ChatPicture { at: 5, path }];
    let id = core.chat_send_with_pictures(
        host.clone(),
        session.id.0,
        "look [Image #1] here".into(),
        "look  here".into(),
        pictures,
    );
    assert!(id.is_some());
    assert!(
        until(|| daemon_text(&desk, session.id).contains("look [Image #1] here<enter>")),
        "{}",
        daemon_text(&desk, session.id)
    );
}

/// S12 on the phone: a group per repository the daemon named, a worktree's
/// rows under its repository with the worktree's name and branch, the rest
/// in one group with no project; a new shell opens in a group's folder.
#[test]
fn the_phone_files_sessions_under_their_repository() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));

    // A repository at `app` and a worktree of it at `app-fix`, as `git
    // worktree add` lays them out (molf-server/src/repo.rs).
    let top = daemon.dirs.state.parent().unwrap().join("code");
    let (main, linked) = (top.join("app"), top.join("app-fix"));
    let own = main.join(".git/worktrees/app-fix");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(own.join("HEAD"), "ref: refs/heads/fix\n").unwrap();
    std::fs::write(own.join("commondir"), "../..\n").unwrap();
    std::fs::create_dir_all(linked.join("src")).unwrap();
    std::fs::write(linked.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
    std::fs::create_dir_all(main.join("src")).unwrap();

    let plain = spawn(&desk, &top, "plain");
    let fix = spawn(&desk, &linked.join("src"), "fix");
    // From the phone, in the repository's folder.
    let id = core.spawn_in(host.clone(), main.join("src").to_string_lossy().into_owned(), 40, 12).expect("spawned");
    assert!(until(|| core.sessions(host.clone()).len() == 3));

    let groups = core.groups(host.clone());
    let projects: Vec<Option<&str>> = groups.iter().map(|g| g.project.as_deref()).collect();
    assert_eq!(projects, vec![Some("app"), None], "{groups:#?}");
    let app = &groups[0];
    let root = app.root.as_deref().expect("a repository has its folder");
    assert!(std::path::Path::new(root).ends_with("code/app"), "{root}");
    // The main checkout's row first, then the worktree's.
    let rows: Vec<u64> = app.rows.iter().map(|r| r.id).collect();
    assert_eq!(rows, vec![id, fix.id.0], "{app:#?}");
    let (here, there) = (&app.rows[0], &app.rows[1]);
    assert_eq!(
        (here.project.as_deref(), here.branch.as_deref(), here.worktree.as_deref()),
        (Some("app"), Some("main"), None)
    );
    assert_eq!(
        (there.project.as_deref(), there.branch.as_deref(), there.worktree.as_deref()),
        (Some("app"), Some("fix"), Some("fix"))
    );
    assert_eq!(groups[1].rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![plain.id.0]);
    assert_eq!((groups[1].root.as_deref(), groups[1].rows[0].project.as_deref()), (None, None));

    // A shell opened in the group's folder lands in it.
    let more = core.spawn_in(host.clone(), root.to_string(), 40, 12).expect("spawned");
    assert!(until(|| core.groups(host.clone())[0].rows.iter().any(|r| r.id == more)));
}

/// A daemon whose home has two Claude Code accounts, each with its
/// address and neither with a token, and two Codex homes — the default
/// never logged in, `.codex-work` with an API key: the usage is never
/// asked of a service, and says why.
fn start_at_home(port: u16) -> (Daemon, std::path::PathBuf) {
    #[cfg(unix)]
    let temp = tempfile::Builder::new().prefix("molf-m").tempdir_in("/tmp").expect("temp dir");
    #[cfg(windows)]
    let temp = tempfile::Builder::new().prefix("molf-m").tempdir().expect("temp dir");
    let home = temp.path().join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(home.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"main@example.com"}}"#).unwrap();
    std::fs::create_dir_all(home.join(".claude-secondary")).unwrap();
    std::fs::write(
        home.join(".claude-secondary/.claude.json"),
        r#"{"oauthAccount":{"emailAddress":"second@example.com"}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::create_dir_all(home.join(".codex-work")).unwrap();
    std::fs::write(home.join(".codex-work/auth.json"), r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-test"}"#).unwrap();
    let home = std::fs::canonicalize(home).unwrap();
    let mut dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    dirs.home = Some(home.clone());
    (start_with_dirs(temp, dirs, port, &[]), home)
}

/// D340, D341: the owner away from the desk sees the host's accounts on
/// the phone and moves the host to another one from there.
#[test]
fn the_phone_sees_the_hosts_accounts_and_switches_them() {
    let (daemon, home) = start_at_home(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    let held =
        until_some(|| core.accounts(host.clone(), molf_mobile::AccountProvider::Claude).filter(|a| a.list.len() == 2));
    let [main, second] = &held.list[..] else { panic!("{held:?}") };
    let secondary = home.join(".claude-secondary").to_string_lossy().into_owned();
    assert_eq!((main.label.as_str(), main.active, main.default), ("main@example.com", true, true));
    assert_eq!((second.label.as_str(), second.active), ("second@example.com", false));
    assert_eq!(second.dir, secondary);
    // No token in this home: nothing to show but why.
    assert!(held.list.iter().all(|a| a.usage == molf_mobile::UsageState::NoCredentials), "{held:?}");
    assert!(held.list.iter().all(|a| a.five_hour.is_none() && a.week.is_none()));
    assert_eq!(held.suggestion, None);
    assert!(noted.accounts.lock().unwrap().contains(&host), "the interface was not told");

    let told = noted.accounts.lock().unwrap().len();
    core.set_account(host.clone(), molf_mobile::AccountProvider::Claude, secondary.clone());
    assert!(
        until(|| core
            .accounts(host.clone(), molf_mobile::AccountProvider::Claude)
            .is_some_and(|a| a.list.iter().any(|a| a.active && a.dir == secondary))),
        "{:?}",
        core.accounts(host.clone(), molf_mobile::AccountProvider::Claude)
    );
    assert!(noted.accounts.lock().unwrap().len() > told, "the choice was not told");
    let shim_reads =
        std::fs::read_to_string(molf_agents::account_file(&daemon.dirs.runtime, molf_agents::Agent::Claude)).unwrap();
    assert_eq!(shim_reads, format!("{secondary}\n"), "the host's shim does not start new runs there");
    core.refresh_usage(host.clone());

    // An account the host does not have: refused, and the person hears it.
    core.set_account(
        host.clone(),
        molf_mobile::AccountProvider::Claude,
        home.join(".claude-gone").to_string_lossy().into_owned(),
    );
    assert!(until(|| noted.notices.lock().unwrap().contains(&Notice::AccountRefused)));
    assert!(
        core.accounts(host, molf_mobile::AccountProvider::Claude)
            .is_some_and(|a| a.list.iter().any(|a| a.active && a.dir == secondary))
    );
}

/// D370, D374: the same host's Codex accounts, on their own — listed with
/// what their logins say, chosen where Codex's shim reads it, and said to
/// move no session.
#[test]
fn the_phone_sees_the_hosts_codex_accounts_and_switches_them() {
    use molf_mobile::AccountProvider::{Claude, Codex};
    let (daemon, home) = start_at_home(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    let held = until_some(|| core.accounts(host.clone(), Codex).filter(|a| a.list.len() == 2));
    assert_eq!((held.provider, held.moves_sessions), (Codex, false));
    let [default, work] = &held.list[..] else { panic!("{held:?}") };
    let work_dir = home.join(".codex-work").to_string_lossy().into_owned();
    assert_eq!((default.default, default.active, default.usage), (true, true, molf_mobile::UsageState::NoCredentials));
    assert_eq!((work.dir.as_str(), work.usage), (work_dir.as_str(), molf_mobile::UsageState::ApiKey));

    core.set_account(host.clone(), Codex, work_dir.clone());
    assert!(until(|| core
        .accounts(host.clone(), Codex)
        .is_some_and(|a| a.list.iter().any(|a| a.active && a.dir == work_dir))));
    let shim_reads =
        std::fs::read_to_string(molf_agents::account_file(&daemon.dirs.runtime, molf_agents::Agent::Codex)).unwrap();
    assert_eq!(shim_reads, format!("{work_dir}\n"));
    // Claude Code's choice is untouched.
    let claude = core.accounts(host, Claude).expect("Claude Code's accounts");
    assert!(claude.moves_sessions && claude.list[0].active);
}

#[test]
fn the_phone_exports_queue_ids_reply_previews_and_dequeue() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).unwrap();
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let id = core.spawn(host.clone(), 80, 24).unwrap();
    assert!(until(|| core.sessions(host.clone()).iter().any(|s| s.id == id)));
    let incarnation = core.sessions(host.clone()).into_iter().find(|s| s.id == id).unwrap().incarnation;
    let queued_id = core.enqueue(host.clone(), id, "next\nmessage".into()).unwrap();
    assert!(until(|| core
        .sessions(host.clone())
        .iter()
        .any(|s| s.id == id && s.queued.first().is_some_and(|m| m.id == queued_id && m.preview == "next message"))));
    core.dequeue(host.clone(), id, queued_id).unwrap();
    assert!(until(|| core.sessions(host.clone()).iter().find(|s| s.id == id).unwrap().queued.is_empty()));
    let transcript = daemon.dirs.state.join("preview.jsonl");
    std::fs::write(&transcript, "{\"type\":\"assistant\",\"message\":{\"content\":\"**Finished**\"}}\n").unwrap();
    let hook = |signal| {
        daemon.hub.agent_event(molf_agents::HookEvent {
            session: id,
            incarnation,
            run: "preview".into(),
            agent: molf_agents::Agent::Claude,
            signal,
        })
    };
    hook(molf_agents::Signal::Started);
    hook(molf_agents::Signal::Conversation { id: "chat".into(), transcript });
    hook(molf_agents::Signal::Done);
    assert!(until(
        || core.sessions(host.clone()).iter().find(|s| s.id == id).unwrap().last_reply.as_deref() == Some("Finished")
    ));
    hook(molf_agents::Signal::Working);
    assert!(until(|| core.sessions(host.clone()).iter().find(|s| s.id == id).unwrap().last_reply.is_none()));
}
