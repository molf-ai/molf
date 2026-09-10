//! The daemon: it owns the ptys, the engine and the screens, and it outlives
//! every window that shows them.
//!
//! This is the seam `research/assembly` wrote down and did not cross. There a
//! session lived in the application and died with it; here the application is
//! a client that comes and goes, and the work does not.

pub mod agent;
pub mod lifecycle;
pub mod paths;
pub mod registry;
pub mod server;

use std::sync::Arc;

/// Runs as the daemon: detach, take the lock, bind, serve. Never returns.
pub fn run() -> anyhow::Result<()> {
    lifecycle::daemonise()?;
    // The lock decides which of several daemons started at the same moment
    // gets to be the daemon. Every loser must return before touching the
    // socket file: unlinking a socket the winner just bound is how you end up
    // with two daemons serving two different sets of sessions.
    let Some(lock) = lifecycle::try_lock()? else {
        return Ok(());
    };
    let listener = lifecycle::bind(&lock)?;
    let mut registry = registry::Registry::new();

    // The shim, before any session: a pty started without it would run an
    // agent nobody hears from.
    match agent::install(&paths::runtime_dir()) {
        Ok(setup) => {
            let socket = setup.socket.clone();
            Arc::get_mut(&mut registry).expect("no clones yet").agent = Some(setup);
            let sink = registry.clone();
            if let Err(error) = agent::listen(&socket, move |session, event, payload| {
                sink.agent_event(session, event, payload);
            }) {
                eprintln!("agent hooks not listening: {error}");
            }
        }
        Err(error) => eprintln!("agent shim not installed: {error}"),
    }

    let pump = registry.clone();
    std::thread::spawn(move || server::pump_forever(pump));

    eprintln!(
        "molfd {} listening on {}",
        env!("CARGO_PKG_VERSION"),
        paths::socket_path().display()
    );
    server::serve(listener, registry);
    drop(lock);
    Ok(())
}

/// Runs the daemon in this process without detaching, for tests: the same
/// server on a socket the caller chose.
pub fn run_in_process(listener: std::os::unix::net::UnixListener) -> Arc<registry::Registry> {
    let registry = registry::Registry::new();
    let pump = registry.clone();
    std::thread::spawn(move || server::pump_forever(pump));
    let serving = registry.clone();
    std::thread::spawn(move || server::serve(listener, serving));
    registry
}

pub mod plugins;
