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
use molf_mobile::{
    ActivityAct, ActivityEntry, ActivityKind, ActivityWhat, CellSize, Core, Grid, HostKind, HostReason, Listener,
    MemoryStorage, OutgoingFile, PictureRect, PictureWhat, RefusedCall, RunsOn, ViewedWhat, VoiceTrouble,
};
use molf_platform::Dirs;
use molf_proto::*;

const WAIT: Duration = Duration::from_secs(15);

/// A view of this many cells that has not said what a cell measures.
fn grid(cols: u16, rows: u16) -> Grid {
    Grid { cols, rows, cell: None }
}

/// Whether `host`'s daemon has voice input on, as the phone heard (V8).
fn voice(core: &Core, host: &str) -> bool {
    core.hosts().iter().any(|h| h.id == host && h.voice)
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
/// Sessions are not brought back after a stop (`sessions.restore`, D336):
/// the phone's tests stop a daemon to see its sessions end, and sessions
/// coming back are the daemon's own tests' (`molf-server/tests/restore.rs`).
/// On Windows the shell is Git Bash's `sh`: the tests type POSIX into it,
/// and the default there is PowerShell.
fn daemon_json_with(config: &Path, port: u16, extra: &str) {
    std::fs::create_dir_all(config).unwrap();
    #[cfg(unix)]
    let shell = String::new();
    #[cfg(windows)]
    let shell = {
        let root =
            std::env::var_os("ProgramFiles").map_or_else(|| "C:\\Program Files".into(), std::path::PathBuf::from);
        let sh = root.join("Git").join("bin").join("sh.exe");
        assert!(sh.is_file(), "{} is missing: the tests need Git for Windows", sh.display());
        format!(r#", "terminal": {{ "shell": {} }}"#, serde_json::to_string(&sh.to_string_lossy()).unwrap())
    };
    std::fs::write(
        config.join("daemon.json"),
        format!(
            r#"{{ "net": {{ "enabled": true, "listen": ["127.0.0.1:{port}"] }}, "sessions": {{ "restore": false }}{shell}{extra} }}"#
        ),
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
    #[cfg(windows)]
    tell_msys_on_failure();
    let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
    daemon_json(&dirs.config, port);
    let hub = molf_server::run_in_process(dirs.clone(), molf_hold::built_for_tests()).expect("daemon");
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

/// A dictation's end as told: the session, the text, whether it went in.
type Dictated = (u64, String, bool);

/// A note as told: the session, its name, its computer's name and its
/// agent's state.
type Note = (u64, String, Option<String>, Option<molf_mobile::AgentDot>);

#[derive(Default)]
struct Noted {
    hosts: Mutex<u32>,
    sessions: Mutex<Vec<String>>,
    screens: Mutex<Vec<u64>>,
    settings: Mutex<Vec<String>>,
    /// The toasts, in the order told.
    toasts: Mutex<Vec<ActivityEntry>>,
    /// The newest Activity list told, by its number.
    activity: Mutex<(u64, Vec<ActivityEntry>)>,
    attention: Mutex<Vec<Note>>,
    dictations: Mutex<Vec<Dictated>>,
    stops: Mutex<Vec<(u64, u32, String)>>,
    /// The pictures handed over to be decoded: the copy's number, the
    /// file, and by how much to reduce it.
    pictures: Mutex<Vec<(u64, Vec<u8>, u32)>>,
    dropped: Mutex<Vec<u64>>,
    /// How many times the viewer was said to draw something else.
    viewed: Mutex<u32>,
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
    fn activity_changed(&self, revision: u64, entries: Vec<ActivityEntry>) {
        let mut activity = self.activity.lock().unwrap();
        if revision > activity.0 {
            *activity = (revision, entries);
        }
    }
    fn toast(&self, entry: ActivityEntry) {
        self.toasts.lock().unwrap().push(entry);
    }
    fn attention(
        &self,
        _host: String,
        session: u64,
        name: String,
        host_name: Option<String>,
        agent: Option<molf_mobile::AgentRow>,
        _notice: Option<molf_mobile::NoticeRow>,
    ) {
        let state = agent.map(|a| a.state);
        self.attention.lock().unwrap().push((session, name, host_name, state));
    }
    fn attention_gone(&self, _host: String, session: u64) {
        self.attention.lock().unwrap().push((session, String::new(), None, None));
    }
    fn dictation_done(&self, _host: String, session: u64, text: String, delivered: bool) {
        self.dictations.lock().unwrap().push((session, text, delivered));
    }
    fn stop_asked(&self, _host: String, session: u64, incarnation: u32, program: String) {
        self.stops.lock().unwrap().push((session, incarnation, program));
    }
    fn picture_arrived(&self, picture: u64, png: Vec<u8>, reduction: u32) {
        self.pictures.lock().unwrap().push((picture, png, reduction));
    }
    fn picture_dropped(&self, picture: u64) {
        self.dropped.lock().unwrap().push(picture);
    }
    fn picture_view_changed(&self) {
        *self.viewed.lock().unwrap() += 1;
    }
}

fn phone(storage: Arc<MemoryStorage>) -> (Arc<Core>, Arc<Noted>) {
    let noted = Arc::new(Noted::default());
    let core = Core::new(storage, noted.clone(), "Pixel 8".into());
    core.foreground();
    (core, noted)
}

impl Noted {
    /// Whether a toast said `what`.
    fn said(&self, what: &ActivityWhat) -> bool {
        self.toasts.lock().unwrap().iter().any(|toast| &toast.what == what)
    }

    /// The Activity list as last told.
    fn listed(&self) -> Vec<ActivityEntry> {
        self.activity.lock().unwrap().1.clone()
    }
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
    core.set_current(host.clone());
    drop(core);

    let (again, _) = phone(MemoryStorage::with(storage.bytes().unwrap()));
    assert_eq!(again.fingerprint(), Some(fingerprint), "a new identity: a second device");
    assert_eq!(again.hosts().len(), 1);
    assert_eq!(again.hosts()[0].id, host);
    assert_eq!(again.current(None), Some(host.clone()), "the app opens on it (D149)");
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
    daemon.hub.stop();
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
        Call::Attach { session: id, cols: 60, rows: 20, interval_ms: None, observer: true, overscan: 0, cell: None },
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

    core.attach(host.clone(), session.id.0, grid(40, 12));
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
    core.resize(host.clone(), session.id.0, grid(60, 20));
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
    // Without the mouse a tap is the interface's: nothing is sent.
    assert!(!core.tap(host.clone(), session.id.0, 3, 2));
    core.paste(host.clone(), session.id.0, "printf '\\033[?1000h\\033[?1006h'; cat -v".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some_and(|s| s.mouse)), "mouse mode not seen");
    core.scroll(host.clone(), session.id.0, -1.5, 3, 2);
    core.scroll(host.clone(), session.id.0, -0.5, 3, 2);
    core.scroll(host.clone(), session.id.0, 1.0, 3, 2);
    // A tap is its click there: the left button pressed and let go (MB12).
    assert!(core.tap(host.clone(), session.id.0, 3, 2));
    // `cat -v` prints them once the line ends. Linux's tty shows them as
    // they come too (`echoctl`); Cygwin's console under ConPTY echoes no
    // mouse report (seen on the Windows stand), so the line is ended here.
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(
        until(|| screen_text(&core, &host, session.id.0)
            .contains("^[[<64;4;3M^[[<64;4;3M^[[<65;4;3M^[[<0;4;3M^[[<0;4;3m")),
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

    // Detached: no more screens; a wrong session is a toast, not a crash.
    core.detach(host.clone(), session.id.0);
    assert!(core.screen(host.clone(), session.id.0).is_none());
    core.attach(host.clone(), 12345, grid(40, 12));
    assert!(until(|| noted.said(&ActivityWhat::Refused { call: RefusedCall::NoSuchSession })));
}

/// DM13: after a stop the next daemon has none of the old sessions. The
/// phone connects to it by itself, and the session it showed is gone from
/// its list and its screen (a showing that survives a reconnect: the
/// network change below).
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
    core.attach(host.clone(), session.id.0, grid(40, 12));
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some()));

    daemon.hub.stop();
    assert!(until(|| daemon.hub.has_left()));
    let temp = daemon._temp;
    drop(daemon.hub);
    std::thread::sleep(Duration::from_millis(500));
    let daemon = start_in(temp, port);
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    assert!(until(|| core.sessions(host.clone()).iter().all(|s| s.id != session.id.0)));
    assert!(!daemon.hub.has_session(session.id));
}

/// DM13–DM20: a daemon that says it restarts keeps its sessions, and the
/// phone treats it as the window does — the host stays shown as connected
/// for the first seconds, the next daemon is tried for at once, and what
/// was typed in the gap reaches the same session there.
#[test]
fn a_restarting_daemon_is_quiet_and_typing_waits_for_the_next() {
    let port = free_port();
    let daemon = start(port);
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    core.attach(host.clone(), session.id.0, grid(40, 12));
    assert!(until(|| core.screen(host.clone(), session.id.0).is_some()));

    daemon.hub.restart();
    assert!(until(|| daemon.hub.has_left()));
    assert_eq!(core.hosts()[0].status.kind, HostKind::Connected, "no flash of not connected");
    core.text(host.clone(), session.id.0, "echo held-across".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    let temp = daemon._temp;
    drop(daemon.hub);

    let daemon = start_in(temp, port);
    assert!(until(|| daemon.hub.has_session(session.id)), "the session was kept");
    assert!(
        until(|| screen_text(&core, &host, session.id.0).contains("\nheld-across")),
        "{}",
        screen_text(&core, &host, session.id.0)
    );
    assert_eq!(names(&core, &host), vec!["term".to_string()]);
}

#[test]
fn the_phone_starts_names_moves_and_stops_sessions() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));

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
    let home = molf_platform::system::canonical(std::env::home_dir().unwrap()).unwrap();
    if !other.cwd.as_path().starts_with(&home) {
        let shown = core.sessions(host.clone()).into_iter().find(|s| s.id == other.id.0).unwrap().cwd;
        assert_eq!(shown, other.cwd.display());
    }
    // Dragged to the top, then to the end: the order is the phone's (D210).
    core.reorder(host.clone(), other.id.0, 0);
    assert!(until(|| core.sessions(host.clone()).first().is_some_and(|s| s.id == other.id.0)));
    core.reorder(host.clone(), other.id.0, 1);
    assert!(until(|| core.sessions(host.clone()).last().is_some_and(|s| s.id == other.id.0)));

    // A shell at its prompt goes without a question (S2, D302). One still
    // reading its startup files may be running something there, and is
    // asked about: the Stop is repeated until the shell waits.
    assert!(until(|| {
        core.stop(host.clone(), id);
        std::thread::sleep(Duration::from_millis(100));
        !daemon.hub.has_session(SessionId(id))
    }));
    assert!(until(|| core.sessions(host.clone()).len() == 1));
    core.stop(host.clone(), id);
    noted.stops.lock().unwrap().clear();

    // A program running is asked about by its name; a yes ends the
    // process asked about. Windows has no `sleep`; its `ping` waits too.
    let (sleeper, wait): (&str, &[&str]) =
        if cfg!(windows) { ("ping", &["-n", "30", "127.0.0.1"]) } else { ("sleep", &["30"]) };
    let busy = match desk.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(&folder),
            program: Some(sleeper.into()),
            args: wait.iter().map(|arg| arg.to_string()).collect(),
            cols: 80,
            rows: 24,
            name: None,
        }),
        WAIT,
    ) {
        CallResult::Spawned { session } => session,
        other => panic!("spawn: {other:?}"),
    };
    assert!(until(|| core.sessions(host.clone()).iter().any(|s| s.id == busy.id.0)));
    core.stop(host.clone(), busy.id.0);
    assert!(until(|| !noted.stops.lock().unwrap().is_empty()));
    // Windows names the program by its image, `PING`.
    let stops: Vec<_> =
        noted.stops.lock().unwrap().iter().map(|(id, at, name)| (*id, *at, name.to_lowercase())).collect();
    assert_eq!(stops, [(busy.id.0, busy.incarnation, sleeper.to_string())]);
    assert!(daemon.hub.has_session(busy.id), "asked, not stopped");
    core.stop_session(host.clone(), busy.id.0, busy.incarnation);
    assert!(until(|| !daemon.hub.has_session(busy.id)));
    // A rename of a session that is gone says that, not that the
    // terminal did not take some input.
    core.rename(host.clone(), id, Some("gone".into()));
    assert!(until(|| noted.said(&ActivityWhat::Refused { call: RefusedCall::NoSuchSession })));
}

/// D210: the order is the phone's, so rows of a host away still move.
#[test]
fn rows_of_a_host_away_still_move() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let (one, two) = (spawn(&desk, &folder, "one"), spawn(&desk, &folder, "two"));
    assert!(until(|| core.sessions(host.clone()).len() == 2));
    daemon.hub.stop();
    assert!(until(|| core.hosts()[0].status.kind != HostKind::Connected));
    let before = core.sessions(host.clone());
    assert_eq!(before.len(), 2, "the rows stay while the host is away");

    core.reorder(host.clone(), two.id.0, 0);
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
    core.attach(host.clone(), session.id.0, grid(40, 12));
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
    core.attach(host.clone(), session.id.0, grid(40, 12));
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
    // A program of its own, not the shell: the shell's first prompt (OSC 133
    // A) may arrive after the reports below, and a prompt ends an agent.
    let program = if cfg!(windows) { ("cmd.exe", vec!["/d", "/k"]) } else { ("/bin/sh", vec!["-c", "exec sleep 600"]) };
    let session = match desk.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(&folder),
            program: Some(program.0.into()),
            args: program.1.into_iter().map(String::from).collect(),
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

    let report = |state| molf_session::ProgramStatus {
        id: None,
        state,
        kind: Some("permission".into()),
        app: Some("claude-code".into()),
        title: None,
        msg: None,
    };
    use molf_session::StatusState::{Blocked, Working};
    daemon.hub.agent_status(session.id, report(Working));
    daemon.hub.agent_status(session.id, report(Blocked));
    assert!(until(|| noted
        .attention
        .lock()
        .unwrap()
        .iter()
        .any(|(s, _, h, k)| *s == session.id.0 && h.is_none() && *k == Some(molf_mobile::AgentDot::Waiting))));
    let count = noted.attention.lock().unwrap().len();
    // The same state again: no second note.
    daemon.hub.agent_status(session.id, report(Blocked));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(noted.attention.lock().unwrap().len(), count, "{:?}", noted.attention.lock().unwrap());
    // Seen from the phone: the note is taken back.
    core.mark_seen(host.clone(), session.id.0);
    assert!(until(|| noted.attention.lock().unwrap().iter().any(|(s, _, _, k)| *s == session.id.0 && k.is_none())));
    // Seen, it still waits for its answer: counted as the desk counts it.
    assert_eq!(core.hosts()[0].waiting, 1);
}

/// D157: with two computers paired, a note says which one its session is
/// on — by the name the host gives itself, as the hosts list shows it.
#[test]
fn a_note_names_its_computer_while_there_are_several() {
    let (first, second) = (start(free_port()), start(free_port()));
    let ((desk1, _), (desk2, _)) = (desk(&first), desk(&second));
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    core.pair(link_of(&desk1)).expect("paired");
    let two = core.pair(link_of(&desk2)).expect("paired");
    assert!(until(|| core.hosts().iter().all(|h| h.status.kind == HostKind::Connected)));
    let edit = SettingEdit { path: vec!["name".into()], value: Some(serde_json::json!("studio")) };
    assert!(matches!(desk2.call_blocking(Call::EditDaemonSettings { edits: vec![edit] }, WAIT), CallResult::Ok));
    assert!(until(|| core.hosts().iter().any(|h| h.id == two && h.name == "studio")), "{:?}", core.hosts());

    let folder = second.dirs.state.parent().unwrap().to_path_buf();
    // Not the shell: its first prompt may end the agent (see above).
    let program = if cfg!(windows) { ("cmd.exe", vec!["/d", "/k"]) } else { ("/bin/sh", vec!["-c", "exec sleep 600"]) };
    let session = match desk2.call_blocking(
        Call::Spawn(Spawn {
            cwd: WirePath::new(&folder),
            program: Some(program.0.into()),
            args: program.1.into_iter().map(String::from).collect(),
            cols: 80,
            rows: 24,
            name: Some("agent".into()),
        }),
        WAIT,
    ) {
        CallResult::Spawned { session } => session,
        other => panic!("spawn: {other:?}"),
    };
    assert!(until(|| !names(&core, &two).is_empty()));
    second.hub.agent_status(
        session.id,
        molf_session::ProgramStatus {
            id: None,
            state: molf_session::StatusState::Blocked,
            kind: Some("permission".into()),
            app: Some("claude-code".into()),
            title: None,
            msg: None,
        },
    );
    assert!(
        until(|| noted.attention.lock().unwrap().iter().any(|(s, _, h, k)| *s == session.id.0
            && h.as_deref() == Some("studio")
            && *k == Some(molf_mobile::AgentDot::Waiting))),
        "{:?}",
        noted.attention.lock().unwrap()
    );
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
    assert_eq!((done[0].0, done[0].2), (session.id.0, false));
    let toasts = noted.toasts.lock().unwrap().clone();
    assert_eq!(toasts.len(), 1);
    assert_eq!(toasts[0].what, ActivityWhat::Voice { trouble: VoiceTrouble::NoApiKey });
    assert_eq!((toasts[0].kind, toasts[0].host.as_deref()), (ActivityKind::Action, Some(host.as_str())));
    assert!(noted.listed().is_empty(), "a toast, not an entry of the list");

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
    let too_long = ActivityWhat::Voice { trouble: VoiceTrouble::TooLong };
    assert!(!noted.said(&too_long), "the ceiling was not kept");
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
    fn activity_changed(&self, _revision: u64, _entries: Vec<ActivityEntry>) {
        if let Some(core) = self.core.get().and_then(std::sync::Weak::upgrade) {
            let _ = core.activity();
        }
    }
    fn toast(&self, _entry: ActivityEntry) {}
    fn attention(
        &self,
        _host: String,
        _session: u64,
        _name: String,
        _host_name: Option<String>,
        _agent: Option<molf_mobile::AgentRow>,
        _notice: Option<molf_mobile::NoticeRow>,
    ) {
    }
    fn attention_gone(&self, _host: String, _session: u64) {}
    fn dictation_done(&self, _host: String, _session: u64, _text: String, _delivered: bool) {}
    fn stop_asked(&self, _host: String, _session: u64, _incarnation: u32, _program: String) {}
    fn picture_arrived(&self, _picture: u64, _png: Vec<u8>, _reduction: u32) {}
    fn picture_dropped(&self, _picture: u64) {}
    fn picture_view_changed(&self) {}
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
    core.attach(host.clone(), id, grid(20, 8));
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
    // does not end a selection by itself.
    // The row typed on is found by what was typed on it, whatever the
    // shell's prompt looks like and however many rows it takes.
    desk.input(session.id, session.incarnation, InputEvent::Text { text: "echo x".into() });
    let (prompt, at) = until_some(|| find_row(&core, &host, id, "echo x"));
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
    assert!(noted.toasts.lock().unwrap().is_empty(), "{:?}", noted.toasts.lock().unwrap());
}

fn until_some<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let mut found = None;
    assert!(until(|| {
        found = check();
        found.is_some()
    }));
    found.unwrap()
}

/// T8 on the phone: a tap on a link opens it in the phone's browser. A URL in
/// the text and an OSC 8 address are links; a file on the daemon's disk is
/// not.
#[test]
fn a_link_under_the_finger_is_the_phones_to_open() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, _) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    let id = session.id.0;
    core.attach(host.clone(), id, grid(40, 20));
    assert!(until(|| core.screen(host.clone(), id).is_some_and(|s| s.cols == 40)));
    core.paste(
        host.clone(),
        id,
        "printf 'go https://x.io/a\\n\\e]8;;https://y.io/b\\e\\\\why\\e]8;;\\e\\\\\\n\\e]8;;file:///etc/hosts\\e\\\\hosts\\e]8;;\\e\\\\\\n'"
            .into(),
    );
    core.key(host.clone(), id, "enter".into(), 0, None);
    // The command echoes the same words, wrapped: rows are found whole.
    let row_of = |text: &str| {
        let screen = core.screen(host.clone(), id)?;
        screen.rows.iter().enumerate().find_map(|(index, row)| {
            let here: String = row.spans.iter().map(|sp| sp.text.as_str()).collect();
            (here.trim_end() == text).then(|| screen.first_row + index as u64)
        })
    };
    assert!(until(|| row_of("hosts").is_some()), "{}", screen_text(&core, &host, id));
    let url_row = row_of("go https://x.io/a").unwrap();
    assert_eq!(core.link_at(host.clone(), id, 5.5, url_row).as_deref(), Some("https://x.io/a"));
    assert_eq!(core.link_at(host.clone(), id, 0.5, url_row), None, "beside it, none");
    let why = row_of("why").unwrap();
    assert_eq!(core.link_at(host.clone(), id, 1.5, why).as_deref(), Some("https://y.io/b"));
    let hosts = row_of("hosts").unwrap();
    assert_eq!(core.link_at(host.clone(), id, 1.5, hosts), None, "the daemon's file is not the phone's");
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
    core.attach(host.clone(), id, grid(52, 20));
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
        let toasts = noted.toasts.lock().unwrap().clone();
        let toast = toasts.iter().find(|t| t.what == ActivityWhat::Voice { trouble: VoiceTrouble::NoApiKey });
        let toast = toast.expect("said");
        assert_eq!((toast.host.clone(), toast.host_name.clone()), (Some(two.clone()), Some(name)));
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
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    assert!(until(|| noted.listed().is_empty()), "a host that serves is no entry: {:?}", noted.listed());
    let fingerprint = core.fingerprint().unwrap();
    assert!(matches!(desk.call_blocking(Call::RevokeDevice { fingerprint }, WAIT), CallResult::Ok));
    assert!(until(|| core.hosts()[0].status.reason == HostReason::NotPaired), "{:?}", core.hosts());
    // D260: only the person can settle it, and by pairing anew.
    let status = core.hosts()[0].status;
    assert_eq!((status.kind, status.action), (HostKind::ActionNeeded, Some(molf_mobile::HostAction::PairAgain)));
    // The same standing is the host's Activity entry (D342).
    let listed = noted.listed();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].what, ActivityWhat::Host { reason: HostReason::NotPaired });
    assert_eq!((listed[0].kind, listed[0].acts.clone()), (ActivityKind::Action, vec![ActivityAct::PairAgain]));
    assert_eq!(core.activity(), listed, "asked, the same list");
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
    core.set_current("a".into());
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
    let kept = serde_json::json!({ "version": 1, "identity": null, "hosts": hosts, "voice_host": null, "order": [], "current": null });
    let storage = MemoryStorage::with(serde_json::to_vec(&kept).unwrap());
    let core = Core::new(storage.clone(), Arc::new(Noted::default()), "Pixel 8".into());
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let core = core.clone();
            std::thread::spawn(move || {
                for name in names(t) {
                    core.set_current(name);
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
    core.attach(host.clone(), id, grid(80, 24));
    let mark = format!("phone-{}", std::process::id());
    core.text(host.clone(), id, format!("echo {mark}\r"));
    assert!(
        until(|| screen_text(&core, &host, id).contains(&format!("\n{mark}"))),
        "{}",
        screen_text(&core, &host, id)
    );
}

/// The phone paints a screen in its own theme, Ayu Dark, whatever the desk
/// told the daemon of its own (T11, D283): the red of the program is the
/// phone's red, the background the phone's.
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
    core.attach(host.clone(), session.id.0, grid(40, 12));
    core.text(host.clone(), session.id.0, r"printf '\033[31mre''d\033[0m\n'".into());
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    let red = || {
        let screen = core.screen(host.clone(), session.id.0)?;
        let span = screen.rows.iter().flat_map(|r| r.spans.iter()).find(|s| s.text.starts_with("red"))?.clone();
        Some((span.fg, screen.fg, screen.bg))
    };
    assert!(until(|| red().is_some()), "{}", screen_text(&core, &host, session.id.0));
    assert_eq!(red(), Some((Some(0xef7177), 0xd5d2c8, 0x0b0e14)));
}

/// The minimal encoder a test needs.
fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// MB15, D364: a program draws a picture in a session the phone shows and
/// types into. The phone asks its daemon for it and hands the interface
/// the PNG, to be decoded as coarsely as it is drawn; once the interface
/// says its copy is there, the screen draws it on the cells the program
/// put it on. The phone's cell went with its size, so the program was
/// told that cell. And the switch off draws nothing, and is kept.
#[cfg(unix)]
#[test]
fn a_picture_a_program_draws_is_fetched_decoded_by_the_interface_and_drawn() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let storage = Arc::new(MemoryStorage::default());
    let (core, noted) = phone(storage.clone());
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    let id = session.id.0;
    assert!(core.show_images(), "shown until the person says otherwise");

    // A small cell, so that a picture of sixteen pixels a side is two of
    // its pixels to one of the phone's over two cells by one.
    let cell = CellSize { width: 4.0, height: 8.0 };
    core.attach(host.clone(), id, Grid { cols: 60, rows: 12, cell: Some(cell) });
    assert!(until(|| core.screen(host.clone(), id).is_some()), "no screen");
    let rgba: Vec<u8> = (0..16 * 16 * 4).map(|i| (i * 7 % 251) as u8).collect();
    let draw = format!("printf '\\033_Ga=T,f=32,s=16,v=16,i=1,c=2,r=1,q=2;{}\\033\\\\'", base64(&rgba));
    core.paste(host.clone(), id, draw);
    core.key(host.clone(), id, "enter".into(), 0, None);

    assert!(until(|| !noted.pictures.lock().unwrap().is_empty()), "the picture never came");
    let (picture, png, reduction) = noted.pictures.lock().unwrap()[0].clone();
    assert_eq!(png[..8], [137, 80, 78, 71, 13, 10, 26, 10], "a PNG, as a daemon sends a client further off");
    assert_eq!((&png[16..20], &png[20..24]), (&16u32.to_be_bytes()[..], &16u32.to_be_bytes()[..]), "16 by 16");
    assert_eq!(reduction, 2, "sixteen of its pixels over eight of the phone's");
    let drawn = || core.screen(host.clone(), id).map(|screen| screen.pictures).unwrap_or_default();
    assert!(
        !drawn().iter().any(|picture| matches!(picture.what, PictureWhat::Here { .. })),
        "not drawn before the interface has its copy: {:?}",
        drawn()
    );

    let told = noted.screens.lock().unwrap().len();
    core.picture_decoded(picture, 8 * 8 * 4);
    assert!(until(|| noted.screens.lock().unwrap().len() > told), "the screen is told to draw again");
    let pictures = drawn();
    let [one] = pictures[..] else { panic!("{pictures:?}") };
    assert_eq!((one.cells.x, one.cells.width, one.cells.height), (0.0, 8.0, 8.0), "two cells by one of 4 by 8");
    let whole: PictureRect = one.cells;
    assert_eq!(one.what, PictureWhat::Here { picture, shown: whole, whole }, "all of it, on its cells");

    // Off: nothing is drawn, the copy is let go, and the choice outlives
    // the app. On again, the picture is asked for anew and drawn.
    core.set_show_images(false);
    assert!(drawn().is_empty(), "{:?}", drawn());
    assert!(!core.show_images());
    assert!(until(|| noted.dropped.lock().unwrap().contains(&picture)), "the copy is not let go");
    let kept = String::from_utf8(storage.bytes().expect("written")).unwrap();
    assert!(kept.contains(r#""show_images":false"#), "{kept}");
    core.set_show_images(true);
    assert!(until(|| noted.pictures.lock().unwrap().len() == 2), "not asked for anew");
    let again = noted.pictures.lock().unwrap()[1].0;
    core.picture_decoded(again, 8 * 8 * 4);
    assert_eq!(drawn()[0].what, PictureWhat::Here { picture: again, shown: whole, whole });

    // The finger on it (MB16): the picture is found under its cells and
    // not beside them, and opened it is drawn from the copy the screen
    // holds. Zoomed to one of its pixels a pixel, a copy of all of it is
    // asked for — for the viewer alone — and let go when the viewer closes.
    let screen = core.screen(host.clone(), id).unwrap();
    let row = screen.first_row + (screen.pictures[0].cells.y / cell.height) as u64;
    let image = core.picture_at(host.clone(), id, 0.5, row, 0.5).expect("a picture under the finger");
    assert_eq!(core.picture_at(host.clone(), id, 1.9, row, 0.5), Some(image));
    assert_eq!(core.picture_at(host.clone(), id, 2.1, row, 0.5), None, "right of it");
    assert_eq!(core.picture_at(host.clone(), id, 0.5, row + 1, 0.5), None, "below it");
    assert_eq!(core.picture_viewed(), None);
    core.picture_view(host.clone(), id, image);
    assert!(until(|| *noted.viewed.lock().unwrap() > 0), "the viewer is not told");
    let viewed = core.picture_viewed().expect("opened");
    assert_eq!((viewed.image, viewed.finer), (image, None));
    assert_eq!(viewed.what, ViewedWhat::Here { picture: again, width: 16, height: 16 });
    // A viewer of eight pixels a side: fitted, the picture is as close
    // as on its cells; a double tap brings it to its own size.
    let fitted = core.picture_view_resized(8.0, 8.0).and_then(|viewed| viewed.at).expect("laid out");
    assert_eq!((fitted.x, fitted.y, fitted.width, fitted.height), (0.0, 0.0, 8.0, 8.0));
    assert_eq!(noted.pictures.lock().unwrap().len(), 2, "nothing more to ask for yet");
    let own = core.picture_view_toggled(4.0, 4.0).and_then(|viewed| viewed.at).expect("laid out");
    assert_eq!((own.x, own.y, own.width, own.height), (-4.0, -4.0, 16.0, 16.0));
    assert!(until(|| noted.pictures.lock().unwrap().len() == 3), "no finer copy asked for");
    let (finer, _, by) = noted.pictures.lock().unwrap()[2].clone();
    assert_eq!(by, 1, "all of its pixels");
    core.picture_decoded(finer, 16 * 16 * 4);
    assert_eq!(core.picture_viewed().unwrap().what, ViewedWhat::Here { picture: finer, width: 16, height: 16 });
    assert_eq!(drawn()[0].what, PictureWhat::Here { picture: again, shown: whole, whole }, "the screen's is its own");
    core.picture_view_closed();
    assert_eq!(core.picture_viewed(), None);
    assert!(until(|| noted.dropped.lock().unwrap().contains(&finer)), "the viewer's copy is not let go");
    // Opened and zoomed a second time, it is asked for a second time:
    // the viewer's size is the phone's, said once.
    core.picture_view(host.clone(), id, image);
    let own = core.picture_view_toggled(4.0, 4.0).and_then(|viewed| viewed.at).expect("laid out as it opens");
    assert_eq!((own.width, own.height), (16.0, 16.0));
    assert!(until(|| noted.pictures.lock().unwrap().len() == 4), "no finer copy asked for the second time");
    let second = noted.pictures.lock().unwrap()[3].0;
    core.picture_decoded(second, 16 * 16 * 4);
    assert_eq!(core.picture_viewed().unwrap().what, ViewedWhat::Here { picture: second, width: 16, height: 16 });
    core.picture_view_closed();
    assert!(until(|| noted.dropped.lock().unwrap().contains(&second)), "the viewer's copy is not let go");

    // Android wants memory back while the picture is on the screen: it
    // is named, and stays.
    core.memory_trimmed();
    assert_eq!(drawn()[0].what, PictureWhat::Here { picture: again, shown: whole, whole });
    assert!(!noted.dropped.lock().unwrap().contains(&again));

    // The phone typed last, so its cell is the session's: a program that
    // asks what a cell measures hears four by eight (T3a).
    core.paste(host.clone(), id, "sh -c \"while read line; do printf '\\033[16t'; done\"".into());
    core.key(host.clone(), id, "enter".into(), 0, None);
    core.text(host.clone(), id, "ask".into());
    core.key(host.clone(), id, "enter".into(), 0, None);
    assert!(until(|| screen_text(&core, &host, id).contains("^[[6;8;4t")), "{}", screen_text(&core, &host, id));
}

/// A file as Kotlin hands it over: read in whatever pieces it likes, at
/// whatever pace; unreadable until `readable`, as a `content://` address
/// whose provider went away.
struct Piecewise {
    name: String,
    readable: std::sync::atomic::AtomicBool,
    data: Vec<u8>,
    at: Mutex<usize>,
    pause: Duration,
}

impl Piecewise {
    fn new(name: &str, data: Vec<u8>) -> Self {
        Piecewise {
            name: name.into(),
            readable: std::sync::atomic::AtomicBool::new(true),
            data,
            at: Mutex::new(0),
            pause: Duration::ZERO,
        }
    }
}

impl OutgoingFile for Piecewise {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn open(&self) -> Option<u64> {
        *self.at.lock().unwrap() = 0;
        self.readable.load(std::sync::atomic::Ordering::Acquire).then_some(self.data.len() as u64)
    }
    fn read(&self, max: u32) -> Vec<u8> {
        std::thread::sleep(self.pause);
        // Shorter than asked, as an InputStream may be.
        let mut at = self.at.lock().unwrap();
        let end = (*at + (max as usize).min(100_000)).min(self.data.len());
        let piece = self.data[*at..end].to_vec();
        *at = end;
        piece
    }
    fn finished(&self) {}
}

/// D315 from the phone: a screenshot goes to the session's computer, and
/// its path into the terminal once it is there; arriving says nothing.
/// One that goes on is a task with its progress (D343), and Stop leaves
/// nothing over there and pastes nothing.
#[test]
fn a_file_from_the_phone_lands_on_the_host_and_its_path_in_the_terminal() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "term");
    assert!(until(|| !names(&core, &host).is_empty()));
    core.attach(host.clone(), session.id.0, grid(80, 12));

    let bytes: Vec<u8> = (0..700_000).map(|i| (i % 249) as u8).collect();
    let path = daemon.dirs.files_dir().join("Screenshot_20261108.png");
    core.paste(host.clone(), session.id.0, "echo got ".into());
    core.send_files(
        host.clone(),
        session.id.0,
        vec![Arc::new(Piecewise::new("Screenshot_20261108.png", bytes.clone()))],
    );
    assert!(
        // Rows joined: a long path wraps.
        until(|| screen_text(&core, &host, session.id.0).replace('\n', "").contains("Screenshot_20261108.png")),
        "{}",
        screen_text(&core, &host, session.id.0)
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    core.key(host.clone(), session.id.0, "enter".into(), 0, None);
    assert!(
        until(|| screen_text(&core, &host, session.id.0).contains("\ngot /")),
        "{}",
        screen_text(&core, &host, session.id.0)
    );
    assert!(noted.toasts.lock().unwrap().is_empty(), "{:?}", noted.toasts.lock().unwrap());

    let mut big = Piecewise::new("big.bin", vec![1u8; 3_000_000]);
    big.pause = Duration::from_millis(40);
    core.send_files(host.clone(), session.id.0, vec![Arc::new(big)]);
    let task = until_some(|| noted.listed().into_iter().find(|e| e.kind == ActivityKind::Progress));
    assert_eq!(task.what, ActivityWhat::Sending { name: "big.bin".into(), files: 1 });
    assert_eq!((task.total, task.acts.clone()), (Some(3_000_000), vec![ActivityAct::Stop]));
    core.act(task.seq, ActivityAct::Stop);
    assert!(noted.listed().is_empty(), "the entry goes at once");
    assert!(until(|| !daemon.dirs.files_dir().join("big.bin").exists()));
    assert!(until(|| !daemon.dirs.files_dir().join(".big.bin.part").exists()));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!screen_text(&core, &host, session.id.0).contains("big.bin"), "nothing pasted");
}

/// D343: a batch that did not arrive is a failure with Retry — a toast and
/// an entry that stays; Retry sends the same batch again, the path goes
/// into the terminal, and the entry is gone.
#[test]
fn a_file_that_did_not_arrive_is_sent_again_by_retry() {
    let daemon = start(free_port());
    let (desk, _) = desk(&daemon);
    let (core, noted) = phone(Arc::new(MemoryStorage::default()));
    let host = core.pair(link_of(&desk)).expect("paired");
    assert!(until(|| core.hosts()[0].status.kind == HostKind::Connected));
    let folder = daemon.dirs.state.parent().unwrap().to_path_buf();
    let session = spawn(&desk, &folder, "files");
    assert!(until(|| !names(&core, &host).is_empty()));

    let shot = Arc::new(Piecewise::new("shot.png", vec![7; 300 * 1024]));
    shot.readable.store(false, std::sync::atomic::Ordering::Release);
    core.send_files(host.clone(), session.id.0, vec![shot.clone()]);
    let not_sent = ActivityWhat::NotSent { name: "shot.png".into(), unreadable: true };
    assert!(until(|| noted.said(&not_sent)), "{:?}", noted.toasts.lock().unwrap());
    let listed = noted.listed();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!((listed[0].kind, listed[0].what.clone()), (ActivityKind::Failure, not_sent));
    assert_eq!(listed[0].acts, [ActivityAct::Retry, ActivityAct::Dismiss]);
    assert_eq!(listed[0].session, Some(session.id.0));

    shot.readable.store(true, std::sync::atomic::Ordering::Release);
    core.act(listed[0].seq, ActivityAct::Retry);
    assert!(
        until(|| daemon_text(&desk, session.id).replace('\n', "").contains("shot.png")),
        "{}",
        daemon_text(&desk, session.id)
    );
    assert!(until(|| noted.listed().is_empty()), "{:?}", noted.listed());
    assert_eq!(noted.toasts.lock().unwrap().len(), 1, "arriving says nothing");
}
