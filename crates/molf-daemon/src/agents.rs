//! Agent adapters on the machine where the pty is (DM15).
//!
//! The shims, the per-run hook settings and the hook socket live in the
//! runtime directory and are the daemon's: a window cannot put a shim into the
//! PATH of a shell it does not run. What the rest of the daemon sees is a
//! signal that has already been translated by the adapter.

use std::sync::Arc;

use molf_settings::paths::Dirs;

use crate::hub::Hub;

pub struct Adapters {
    pub env: Vec<(String, String)>,
    socket: std::path::PathBuf,
}

/// A failure here is not fatal: sessions start without the shim, and an agent
/// in them is known only by its process — `unknown`, honestly (P35).
pub fn install(dirs: &Dirs) -> Adapters {
    let hook_bin = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("molf-hook")))
        .unwrap_or_else(|| "molf-hook".into());
    let env = match molf_agents::install(&dirs.shim_dir(), &dirs.runtime, &hook_bin) {
        Ok(installed) => {
            for adapter in &installed.adapters {
                eprintln!(
                    "agent adapter {}: version {} supported={}",
                    adapter.name,
                    adapter.version.as_deref().unwrap_or("not found"),
                    adapter.supported
                );
            }
            installed.env
        }
        Err(error) => {
            eprintln!("agent adapters not installed: {error}");
            Vec::new()
        }
    };
    Adapters { env, socket: dirs.hooks_socket() }
}

pub fn listen(hub: &Arc<Hub>, adapters: Adapters) {
    let weak = Arc::downgrade(hub);
    let result = molf_agents::listen(
        &adapters.socket,
        Arc::new(move |event| {
            if let Some(hub) = weak.upgrade() {
                hub.agent_event(event);
            }
        }),
    );
    match result {
        // Lives as long as the daemon does.
        Ok(handle) => std::mem::forget(handle),
        Err(error) => eprintln!("agent hooks not listening: {error}"),
    }
}
