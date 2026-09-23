//! The daemon: it owns the ptys, the engine and the list of sessions, and it
//! outlives every window that shows them (A2).
//!
//! The window comes to it and goes; the work goes on. Nothing here knows GPUI
//! or a layout, and nothing here produces a sentence a person reads: what
//! crosses the wire is codes and data (L3).

pub mod agents;
pub mod clock;
pub mod config;
pub mod convert;
pub mod entry;
pub mod hub;
pub mod launch;
pub mod lifecycle;
mod names;
pub mod pump;
mod process_watch;
pub mod server;
pub mod settings;
pub mod state;

use std::sync::Arc;

use molf_platform::Dirs;

use crate::{hub::Hub, launch::Launcher};

/// Runs as the daemon: detach, take the lock, bind, serve. Returns only when
/// another daemon already holds the lock.
pub fn run(dirs: Dirs) -> std::io::Result<()> {
    lifecycle::daemonise(&dirs)?;
    abort_on_panic();
    // The lock decides which of several daemons started at the same moment
    // gets to be the daemon. Every loser must leave before touching the
    // socket file: unlinking a socket the winner just bound is how you end up
    // with two daemons serving two different sets of sessions (DM2).
    let Some(lock) = lifecycle::try_lock(&dirs)? else {
        return Ok(());
    };
    let listener = lifecycle::bind(&dirs, &lock)?;
    let hub = assemble(dirs);
    eprintln!("molf daemon {} run {} listening on {}", env!("CARGO_PKG_VERSION"), hub.run, hub.dirs.socket().display());
    server::serve(listener, hub);
    drop(lock);
    Ok(())
}

/// The same daemon inside the calling process, without detaching and without
/// the lock, on the socket of `dirs` — for tests, which each get their own
/// (DM7). `exit` is replaced so that idle-exit and Shutdown end the serving,
/// not the test runner.
pub fn run_in_process(dirs: Dirs) -> std::io::Result<Arc<Hub>> {
    dirs.ensure_runtime()?;
    let _ = std::fs::remove_file(dirs.socket());
    let listener = std::os::unix::net::UnixListener::bind(dirs.socket())?;
    let hub = assemble(dirs);
    hub.on_exit(|| {});
    let serving = hub.clone();
    std::thread::spawn(move || server::serve(listener, serving));
    Ok(hub)
}

/// A panic anywhere ends the daemon. Unwinding would leave a poisoned lock
/// behind — every later call on it panics in turn — or a dead helper thread
/// such as the clock, and the result is a daemon that accepts connections
/// and serves none of them. Dying is the recovery that is designed: the next
/// window starts a new daemon, which brings every session back (DM13).
///
/// A hook rather than `panic = "abort"` in the profile: the window shares the
/// binary, and there a panic in one view need not take everything down.
fn abort_on_panic() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // The message and the place go to the daemon's log first.
        report(info);
        std::process::abort();
    }));
}

fn assemble(dirs: Dirs) -> Arc<Hub> {
    let config_file = settings::open(&dirs);
    // The shim and the hook socket before any session: a pty started without
    // them would run an agent nobody hears from (DM15).
    agents::install(&dirs);
    let launcher = Launcher::install(&dirs);
    let hub = Hub::new(dirs, config_file.config(), launcher);
    config_file.attach(&hub);
    agents::listen(&hub);

    let pumping = hub.clone();
    std::thread::Builder::new().name("pump".into()).spawn(move || pump::run(pumping)).expect("pump thread");
    // A daemon started by a command that then never connects must not stay
    // for ever; one started by a window is kept alive by its connection.
    hub.consider_idle_exit();
    hub
}
