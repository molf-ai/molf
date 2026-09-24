//! Agent adapters on the machine where the pty is (DM15).
//!
//! The shims, the per-run hook settings and the hook socket live in the
//! runtime directory and are the daemon's: a window cannot put a shim into the
//! PATH of a shell it does not run. What the rest of the daemon sees is a
//! signal that has already been translated by the adapter.

use std::sync::Arc;

use molf_platform::Dirs;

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
        for report in &reports {
            match report.outcome {
                molf_agents::Outcome::Attached { .. } => tracing::info!("{report}"),
                _ => tracing::warn!("{report}"),
            }
        }
    });
    if let Err(error) = installed {
        tracing::warn!("agent adapters not installed: {error}");
    }
}

/// Listens for hooks until the returned listener is shut down, which also
/// removes the socket. `None`: sessions run on, and their agents are known
/// only by their processes.
pub fn listen(hub: &Arc<Hub>) -> Option<molf_agents::ListenerHandle> {
    let weak = Arc::downgrade(hub);
    let listening = molf_agents::listen(&hub.dirs.hooks_socket(), move |event| {
        if let Some(hub) = weak.upgrade() {
            hub.agent_event(event);
        }
    });
    listening.map_err(|error| tracing::warn!("agent hooks not listening: {error}")).ok()
}
