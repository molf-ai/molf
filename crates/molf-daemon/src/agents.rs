//! Agent adapters on the machine where the pty is (DM15).
//!
//! The shims, the per-run hook settings and the hook socket live in the
//! runtime directory and are the daemon's: a window cannot put a shim into the
//! PATH of a shell it does not run. What the rest of the daemon sees is a
//! signal that has already been translated by the adapter.

use std::sync::Arc;

use molf_settings::paths::Dirs;

use crate::hub::Hub;

/// A failure here is not fatal: sessions start without the shim, and an agent
/// in them is known only by its process — `unknown`, honestly (P35). What
/// became of each adapter is logged once its CLI's version is known.
pub fn install(dirs: &Dirs) {
    let hook_bin = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("molf-hook")))
        .unwrap_or_else(|| "molf-hook".into());
    let installed = molf_agents::install(&dirs.shim_dir(), &dirs.runtime, &hook_bin, |reports| {
        reports.iter().for_each(|report| eprintln!("{report}"));
    });
    if let Err(error) = installed {
        eprintln!("agent adapters not installed: {error}");
    }
}

/// Listens for hooks until the daemon leaves; the hub keeps the listener and
/// shuts it down on its way out, which also removes the socket.
pub fn listen(hub: &Arc<Hub>) {
    let weak = Arc::downgrade(hub);
    let listening = molf_agents::listen(&hub.dirs.hooks_socket(), move |event| {
        if let Some(hub) = weak.upgrade() {
            hub.agent_event(event);
        }
    });
    match listening {
        Ok(handle) => *hub.hooks.lock().unwrap() = Some(handle),
        Err(error) => eprintln!("agent hooks not listening: {error}"),
    }
}
