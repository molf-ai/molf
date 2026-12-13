//! `status` and `stop`: the daemon from a terminal, where there is no
//! tray. `status` connects as a watcher and keeps no daemon that was about
//! to leave; `stop` asks the daemon's master, as every stop is asked.
//! Neither starts one, but for `stop` when sessions live in holders
//! with no daemon at all. `pair` and `devices` are the
//! pairing dialog and the device list for a machine without a window;
//! `pair` starts the daemon like the window does, since without one there
//! would be nothing to pair with.
//!
//! Every one of them finds the daemon the way the window does
//! (`molf_client::daemon`), so a daemon of another protocol is never spoken
//! to: `status` names it, `stop` stops it all the same, and `pair`
//! and `devices` say so and leave it running — its sessions are the
//! person's. `restart` puts this build in its place, the sessions kept.
//!
//! They live here and not in `molf` so that a server without a window has
//! them too: a phone pairs with a server the same way.
//! `molf --status` and the rest hand over to these.

use std::{
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use chrono::{Local, TimeZone as _};
use molf_client::{
    Client, Event, Sink,
    daemon::{self, NoDaemon},
};
use molf_platform::{Dirs, running};
use molf_proto::{
    Call, CallResult, ClientHello, DeviceInfo, Encoding, PairingClosedReason, RefusedReason, Role, Update,
};

use crate::t;

/// How long an answer may take. The daemon answers these at once; a daemon
/// that does not is itself the news.
const ANSWER: Duration = Duration::from_secs(5);
/// How long a leaving process waits for its close frame to be written.
const GOODBYE: Duration = Duration::from_millis(500);

/// How long a command waits for a daemon it starts: one that cannot start
/// here at all leaves the lock free.
const GONE: Duration = Duration::from_secs(10);

/// Which command the person typed: `molf --status` hands over to
/// `molf-server status`, and a hint names the stop they would type.
#[derive(Clone, Copy)]
pub enum Typed {
    Molf,
    Server,
}

/// That a daemon of another build runs here, with how to stop it in the
/// person's own words: a whole sentence per command (rule 3). `sessions`
/// are counted by their holders' names, as `starting` counts them: a daemon
/// of another protocol is not asked.
fn other_build(build: String, sessions: Option<usize>, typed: Typed) -> String {
    match (sessions, typed) {
        (Some(count), Typed::Server) => t!("cli-daemon-other-build-running", build = build, count = count),
        (Some(count), Typed::Molf) => t!("cli-daemon-other-build-running-molf", build = build, count = count),
        (None, Typed::Server) => t!("cli-daemon-other-build", build = build),
        (None, Typed::Molf) => t!("cli-daemon-other-build-molf", build = build),
    }
}

/// Why there is no daemon to talk to, as a whole sentence per case: only
/// the system's own words for an error go into a slot (rule 3).
fn no_daemon(error: NoDaemon, typed: Typed) -> String {
    match error {
        NoDaemon::OtherBuild { build } => other_build(build, None, typed),
        NoDaemon::NotRunning(_) => t!("cli-daemon-not-running"),
        NoDaemon::NotStopped(error) => t!("cli-daemon-other-not-stopped", error = error.to_string()),
        NoDaemon::NotStarted(error) => t!("cli-daemon-not-started", error = error.to_string()),
        NoDaemon::Cancelled => t!("cli-daemon-cancelled"),
        NoDaemon::GaveUp(after) => t!("cli-daemon-gave-up", seconds = after.as_secs()),
    }
}

/// 0 — running, 1 — not running, 2 — running and not answering (starting),
/// or a daemon of another build, which is not spoken to.
pub fn status(dirs: &Dirs, typed: Typed) -> i32 {
    let client = match connect(dirs) {
        Ok(connected) => connected,
        Err(NoDaemon::OtherBuild { build }) => {
            println!("{}", other_build(build, Some(held(dirs)).filter(|count| *count > 0), typed));
            return 2;
        }
        Err(_) if running::lock_held(dirs).unwrap_or(false) => return starting(dirs),
        Err(_) => {
            println!("{}", t!("cli-daemon-not-running"));
            return 1;
        }
    };
    let answer = client.call_blocking(Call::ListSessions, ANSWER);
    // Said goodbye before `exit` cuts the thread off: a reset in the
    // daemon's log for every `--status` would make the log cry wolf.
    client.close(GOODBYE);
    match answer {
        CallResult::Sessions { sessions } => {
            println!("{}", t!("cli-daemon-running", count = sessions.len()));
            0
        }
        other => {
            // What came instead is for `MOLF_LOG`, not for the person: a
            // catalogue slot takes no ready-made fragments.
            tracing::debug!(?other, "the daemon answered ListSessions with something else");
            eprintln!("{}", t!("cli-daemon-no-answer"));
            2
        }
    }
}

/// The lock held and nobody at the socket: a worker in the pause after a
/// crash, or one still starting. Said as it is, with the sessions
/// counted by their holders' names — not by connecting to them, which
/// only a daemon does. 2, as for a daemon that does not answer.
fn starting(dirs: &Dirs) -> i32 {
    println!("{}", t!("cli-daemon-starting", count = held(dirs)));
    2
}

/// How many holders' names lie in `runtime/h`: the sessions a daemon would
/// take over. A name a holder left in dying counts until a daemon removes
/// it.
fn held(dirs: &Dirs) -> usize {
    std::fs::read_dir(dirs.holders())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| molf_hold::is_holder_name(&entry.path()))
        .count()
}

/// A daemon that is not there is success with nothing to do: the
/// person wanted it gone, and it is — unless sessions live in
/// holders with no daemon at all, which a daemon is started for, to stop
/// them. Otherwise asked of the master as every stop is, whatever
/// the daemon's build and whether its worker answers: a worker in
/// the pause after a crash, one still starting and one that hangs are
/// stopped the same way.
pub fn stop(dirs: &Dirs) -> i32 {
    if running::daemon(dirs) == running::Daemon::None {
        if held(dirs) == 0 {
            println!("{}", t!("cli-daemon-not-running"));
            return 0;
        }
        // Started to be stopped: the master's record is whole once its
        // worker answers.
        if let Err(error) = reach_watcher(dirs, Absent::Start, None).map(|client| client.close(GOODBYE)) {
            eprintln!("{}", no_daemon(error, Typed::Server));
            return 2;
        }
    }
    match running::stop(dirs) {
        Ok(()) => {
            println!("{}", t!("cli-daemon-stopped"));
            0
        }
        Err(error) => {
            tracing::warn!("the daemon did not stop: {error}");
            eprintln!("{}", t!("cli-daemon-not-stopped"));
            2
        }
    }
}

/// The daemon replaced by this build's, its sessions kept:
/// for scripts and uninstallers, what a window does when it brings its
/// build. A signal rather than a call, so it works across
/// protocols; then the wait for the lock to come free, this build started
/// and waited for, and the lock's record read. Clients that heard the
/// restart start no daemon for a while (`RESTART_HOLD`), so this build is
/// the one that comes — unless a client of another build started one
/// after all, which is said, with that build, rather than taken for done.
pub fn restart(dirs: &Dirs, build: &str) -> i32 {
    if running::daemon(dirs) == running::Daemon::None {
        println!("{}", t!("cli-daemon-not-running"));
        return 0;
    }
    if let Err(error) = running::restart(dirs) {
        tracing::warn!("the daemon did not restart: {error}");
        eprintln!("{}", t!("cli-daemon-not-stopped"));
        return 2;
    }
    // A client that does not hold back after a restart started the next
    // daemon first (`running::restart`). Bringing this build restarts it
    // once more; said, so the second restart is not a surprise in the log.
    if let running::Daemon::Running { build: other, .. } = running::daemon(dirs)
        && other != build
    {
        println!("{}", t!("cli-restart-other-first", build = other));
    }
    let reached = reach_watcher(dirs, Absent::Start, Some(build)).map(|client| client.close(GOODBYE));
    restarted(dirs, build, reached)
}

/// What a restart came to, as the lock's record says once a daemon serves:
/// this build's — done; another's — said, and 2.
fn restarted(dirs: &Dirs, build: &str, reached: Result<(), NoDaemon>) -> i32 {
    let came = match reached {
        Ok(()) => running::build(dirs),
        Err(NoDaemon::OtherBuild { build }) => Some(build),
        Err(error) => {
            eprintln!("{}", no_daemon(error, Typed::Server));
            return 2;
        }
    };
    match came {
        Some(other) if other != build => {
            eprintln!("{}", t!("cli-restart-other-build", build = other));
            2
        }
        // A daemon in a test holds no lock and writes no record: the one
        // that answered is this build's, which was started.
        _ => {
            println!("{}", t!("cli-restarted"));
            0
        }
    }
}

/// The pairing code in the terminal: starts the daemon when none
/// answers, shows the QR and the link, and waits until the window closes —
/// paired, failed, or expired. 0 — paired; 1 — not paired; 2 — no daemon.
pub fn pair(dirs: &Dirs, typed: Typed) -> i32 {
    let (events, updates) = channel::<Option<(u64, PairingClosedReason)>>();
    let sink: Sink = Box::new(move |event| match event {
        Event::Update(update) => {
            if let Update::PairingClosed { id, reason } = *update {
                let _ = events.send(Some((id, reason)));
            }
        }
        Event::Closed { .. } => {
            let _ = events.send(None);
        }
    });
    let client = match reach(dirs, Absent::Start, Part::Window, None, sink) {
        Ok(client) => client,
        Err(Reach::Daemon(NoDaemon::OtherBuild { build })) => {
            eprintln!("{}", other_build(build, None, typed));
            return 2;
        }
        Err(Reach::Daemon(error)) => {
            eprintln!("{}", no_daemon(error, typed));
            return 2;
        }
        Err(Reach::Silent) => {
            eprintln!("{}", t!("cli-daemon-no-answer"));
            return 2;
        }
    };
    match client.call_blocking(Call::OpenPairing, ANSWER) {
        CallResult::PairingOpened { id, link, addrs, fingerprint, name, expires_in_secs } => {
            println!("{}", t!("cli-pair-scan"));
            println!();
            match qrcode::QrCode::new(link.as_bytes()) {
                Ok(code) => {
                    use qrcode::render::unicode::Dense1x2;
                    let picture =
                        code.render::<Dense1x2>().dark_color(Dense1x2::Light).light_color(Dense1x2::Dark).build();
                    println!("{picture}");
                }
                Err(error) => tracing::warn!("the pairing link does not fit a QR code: {error}"),
            }
            println!();
            println!("{link}");
            println!();
            println!(
                "{}",
                t!("cli-pair-this-host", name = name, fingerprint = short(&fingerprint), addrs = addrs.join(", "))
            );
            println!("{}", t!("cli-pair-waiting", minutes = expires_in_secs.div_ceil(60)));
            wait_for_pairing(&updates, id, Duration::from_secs(expires_in_secs) + ANSWER)
        }
        CallResult::Error(error) => {
            let text = match error.reason() {
                Some(RefusedReason::NetDisabled) => {
                    t!("cli-pair-net-disabled", path = dirs.daemon_file().display().to_string())
                }
                Some(RefusedReason::NoAddress) => t!("cli-pair-no-address"),
                _ => t!("cli-pair-error", error = error.to_string()),
            };
            eprintln!("{text}");
            1
        }
        other => {
            tracing::debug!(?other, "the daemon answered OpenPairing with something else");
            eprintln!("{}", t!("cli-daemon-no-answer"));
            2
        }
    }
}

fn wait_for_pairing(updates: &Receiver<Option<(u64, PairingClosedReason)>>, id: u64, wait: Duration) -> i32 {
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match updates.recv_timeout(left) {
            // A code this process did not open: nothing of ours closed.
            Ok(Some((other, _))) if other != id => continue,
            Ok(Some((_, PairingClosedReason::Paired))) => {
                println!("{}", t!("cli-pair-paired"));
                return 0;
            }
            Ok(Some((_, PairingClosedReason::Failed))) => {
                eprintln!("{}", t!("cli-pair-failed"));
                return 1;
            }
            Ok(Some((_, PairingClosedReason::Expired))) | Err(_) => {
                eprintln!("{}", t!("cli-pair-expired"));
                return 1;
            }
            Ok(None) => {
                eprintln!("{}", t!("cli-daemon-gone"));
                return 2;
            }
        }
    }
}

/// The paired phones, or with `revoke` one of them forgotten. Lists by
/// the first eight digits of the fingerprint; `--revoke` takes the whole
/// one or a prefix that names exactly one device.
pub fn devices(dirs: &Dirs, revoke: Option<&str>, typed: Typed) -> i32 {
    let client = match connect(dirs) {
        Ok(connected) => connected,
        Err(NoDaemon::OtherBuild { build }) => {
            eprintln!("{}", other_build(build, None, typed));
            return 2;
        }
        Err(_) if running::lock_held(dirs).unwrap_or(false) => return starting(dirs),
        Err(_) => {
            println!("{}", t!("cli-daemon-not-running"));
            return 1;
        }
    };
    let devices = match client.call_blocking(Call::ListDevices, ANSWER) {
        CallResult::Devices { devices } => devices,
        other => {
            tracing::debug!(?other, "the daemon answered ListDevices with something else");
            eprintln!("{}", t!("cli-daemon-no-answer"));
            return 2;
        }
    };
    let Some(prefix) = revoke else {
        if devices.is_empty() {
            println!("{}", t!("cli-devices-none"));
        }
        for device in &devices {
            println!("{}", t!("cli-device-line", name = device.name.clone(), fingerprint = short(&device.fingerprint)));
            println!("{}", dates(device));
        }
        return 0;
    };
    let prefix = prefix.trim().to_ascii_lowercase();
    let matching: Vec<_> = devices.iter().filter(|d| d.fingerprint.starts_with(&prefix)).collect();
    let [device] = matching.as_slice() else {
        eprintln!("{}", t!("cli-device-not-found", fingerprint = prefix));
        return 1;
    };
    match client.call_blocking(Call::RevokeDevice { fingerprint: device.fingerprint.clone() }, ANSWER) {
        CallResult::Ok => {
            println!(
                "{}",
                t!("cli-device-revoked", name = device.name.clone(), fingerprint = short(&device.fingerprint))
            );
            0
        }
        other => {
            tracing::debug!(?other, "RevokeDevice was not carried out");
            eprintln!("{}", t!("cli-device-not-found", fingerprint = prefix));
            1
        }
    }
}

/// A watcher's connection. A daemon that answers no hello is reported as
/// not running: there is nothing these commands could do with it either
/// way.
fn connect(dirs: &Dirs) -> Result<Arc<Client>, NoDaemon> {
    reach_watcher(dirs, Absent::Report, None)
}

/// As `connect`, with what to do when no daemon runs said by the caller;
/// with `bring`, one of `bring`'s build, put in the place of one of another
/// build (`daemon::ensure`'s `bring`).
fn reach_watcher(dirs: &Dirs, absent: Absent, bring: Option<&str>) -> Result<Arc<Client>, NoDaemon> {
    match reach(dirs, absent, Part::Watcher, bring, Box::new(|_| {})) {
        Ok(client) => Ok(client),
        Err(Reach::Daemon(error)) => Err(error),
        Err(Reach::Silent) => Err(NoDaemon::NotRunning(std::io::Error::other("no hello"))),
    }
}

enum Reach {
    /// No daemon of this protocol to talk to.
    Daemon(NoDaemon),
    /// One answered the socket and then not the handshake.
    Silent,
}

/// What a command does when no daemon runs.
#[derive(Clone, Copy)]
enum Absent {
    /// Starts one: this same file with `daemon`, on the same directories.
    Start,
    /// Says so, and leaves none behind.
    Report,
}

/// What a command is to the daemon it reaches.
#[derive(Clone, Copy)]
enum Part {
    /// Looks and asks; no session is shown to it.
    Watcher,
    /// Attaches to sessions as a window does.
    Window,
}

/// The daemon of this protocol, `absent` deciding whether one is started
/// when none runs; with `bring`, one of any other build is replaced by
/// this one first.
fn reach(dirs: &Dirs, absent: Absent, part: Part, bring: Option<&str>, sink: Sink) -> Result<Arc<Client>, Reach> {
    let mut spawn = || daemon::spawn(&std::env::current_exe()?, dirs);
    let start: Option<&mut dyn FnMut() -> std::io::Result<()>> = match absent {
        Absent::Start => Some(&mut spawn),
        Absent::Report => None,
    };
    // Bounded: a daemon that cannot start here at all leaves the lock free,
    // and a command must come back with that rather than start it for ever.
    let wait = daemon::Wait { give_up: Some(GONE), ..Default::default() };
    let stream = daemon::ensure(dirs, molf_proto::WIRE, start, bring, false, &wait).map_err(Reach::Daemon)?;
    let name = format!("molf-cli/{}", env!("CARGO_PKG_VERSION"));
    let hello = match part {
        Part::Watcher => ClientHello::new(&name, Role::Watcher),
        Part::Window => ClientHello::window(&name),
    };
    let (framed, hello) = molf_client::over(stream, Encoding::MessagePack, hello).map_err(|error| {
        tracing::debug!("the daemon's handshake: {error}");
        Reach::Silent
    })?;
    Client::start(framed, hello, sink).map_err(|_| Reach::Silent)
}

/// The first eight hex digits: what a person compares by eye. The window
/// shows the same (`molf/src/gui/settings/devices/words.rs`).
fn short(fingerprint: &str) -> String {
    fingerprint.chars().take(8).collect()
}

/// When the phone was paired and last seen, exactly, in the host's own
/// time zone — a phone paired in the evening must not read as paired the
/// next morning. Two whole sentences, never a fragment in a slot.
fn dates(device: &DeviceInfo) -> String {
    let local = |secs: u64| match Local.timestamp_opt(secs as i64, 0).single() {
        Some(at) => at.format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    };
    let paired = local(device.paired_at);
    match device.last_seen {
        Some(at) => t!("device-dates-seen", paired = paired, seen = local(at)),
        None => t!("device-dates-never-seen", paired = paired),
    }
}

#[cfg(test)]
mod no_daemon_tests {
    use super::*;

    /// Every reason is a sentence of the catalogue; what goes into a
    /// slot is the system's own words for the error, never an English
    /// sentence of molf's.
    #[test]
    fn each_reason_is_a_whole_sentence() {
        let io = || std::io::Error::other("Permission denied");
        let said = no_daemon(NoDaemon::NotStarted(io()), Typed::Molf);
        assert!(said.ends_with("Permission denied"), "{said}");
        assert!(!said.contains("cannot start the daemon"), "molf's English in a slot: {said}");
        for error in [
            NoDaemon::NotRunning(io()),
            NoDaemon::NotStopped(io()),
            NoDaemon::Cancelled,
            NoDaemon::GaveUp(Duration::from_secs(10)),
            NoDaemon::OtherBuild { build: "a1b2c3d".into() },
        ] {
            let shown = format!("{error}");
            let said = no_daemon(error, Typed::Server);
            assert!(!said.is_empty() && !said.contains(&shown), "{said}");
        }
    }

    /// A restart is done only when the daemon that came is of this
    /// build, as its lock's record says; one of another build that took the
    /// lock is a failure, whether it speaks this protocol or not.
    #[test]
    fn a_restart_reports_the_build_that_came() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
        dirs.ensure_runtime().unwrap();
        let lock =
            std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dirs.lock()).unwrap();
        assert!(running::try_lock(&lock, true).unwrap());
        let me = std::process::id();
        let exe = std::path::Path::new("/x/molf-server");
        std::fs::write(dirs.lock(), running::record(me, "ours", molf_proto::WIRE, exe)).unwrap();
        assert_eq!(restarted(&dirs, "ours", Ok(())), 0);
        std::fs::write(dirs.lock(), running::record(me, "theirs", molf_proto::WIRE, exe)).unwrap();
        assert_eq!(restarted(&dirs, "ours", Ok(())), 2, "another build of this protocol took the lock");
        let other = Err(NoDaemon::OtherBuild { build: "theirs".into() });
        assert_eq!(restarted(&dirs, "ours", other), 2, "another protocol's");
        let gave_up = Err(NoDaemon::GaveUp(Duration::from_secs(10)));
        assert_eq!(restarted(&dirs, "ours", gave_up), 2, "none came");
        drop(lock);
    }

    /// The sentence names the build that came, in its own slot.
    #[test]
    fn the_build_that_came_is_named() {
        let said = t!("cli-restart-other-build", build = "a1b2c3d");
        assert!(said.contains("a1b2c3d"), "{said}");
        let said = t!("cli-restart-other-first", build = "a1b2c3d");
        assert!(said.contains("a1b2c3d"), "{said}");
    }
}
