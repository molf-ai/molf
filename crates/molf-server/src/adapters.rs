//! Agent adapters on the machine where the pty is (DM15).
//!
//! The shims, the per-run hook settings and the hook socket live in the
//! runtime directory and are the daemon's: a window cannot put a shim into the
//! PATH of a shell it does not run. What the rest of the daemon sees is a
//! signal that has already been translated by the adapter.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use molf_agents::{Agent, Outcome, Report};
use molf_platform::Dirs;
use molf_proto::{AgentHooks, InstalledAgent, WirePath};

use crate::hub::Hub;

/// A failure here is not fatal: sessions start without the shim, and an agent
/// in them is known only by its process — `unknown`, honestly (P35). What
/// became of each adapter is logged once its CLI's version is known, put
/// into `found` for the settings window, and handed to `then`.
pub fn install(
    dirs: &Dirs,
    found: Arc<Mutex<Vec<InstalledAgent>>>,
    then: impl FnOnce(Vec<InstalledAgent>) + Send + 'static,
) {
    // The hook is `molf-server` itself, called through a link named
    // `molf-hook` (D202). By name rather than `current_exe` alone: inside a
    // test the executable is the test runner, and a hook must never run that.
    let hook_bin = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(format!("molf-server{}", std::env::consts::EXE_SUFFIX)))
        .unwrap_or_else(|| "molf-server".into());
    let shim_dir = dirs.shim_dir();
    {
        let mut found = found.lock().unwrap();
        if found.is_empty() {
            *found = Agent::ALL.iter().map(|agent| checking(*agent, &shim_dir)).collect();
        }
    }
    let (reported, shims) = (found.clone(), shim_dir.clone());
    // Told once either way: by the version check, or at once when nothing
    // could be installed — a rescan waiting for a check that never runs
    // would never be answered.
    let then = Arc::new(Mutex::new(Some(then)));
    let told = then.clone();
    let installed = molf_agents::install(&shim_dir, &dirs.runtime, &hook_bin, move |reports| {
        for report in &reports {
            match report.outcome {
                Outcome::Attached { .. } => tracing::info!("{report}"),
                _ => tracing::warn!("{report}"),
            }
        }
        let agents: Vec<InstalledAgent> = reports.iter().map(|report| installed(report, &shims)).collect();
        *reported.lock().unwrap() = agents.clone();
        if let Some(then) = told.lock().unwrap().take() {
            then(agents);
        }
    });
    if let Err(error) = installed {
        tracing::warn!("agent adapters not installed: {error}");
        let detail = error.to_string();
        let agents = {
            let mut found = found.lock().unwrap();
            for agent in found.iter_mut() {
                agent.hooks = AgentHooks::Failed { detail: detail.clone() };
            }
            found.clone()
        };
        if let Some(then) = then.lock().unwrap().take() {
            then(agents);
        }
    }
}

fn checking(agent: Agent, shims: &Path) -> InstalledAgent {
    InstalledAgent {
        name: agent.name().to_string(),
        path: on_path(agent, shims).map(WirePath::new),
        version: None,
        hooks: AgentHooks::Checking,
    }
}

fn installed(report: &Report, shims: &Path) -> InstalledAgent {
    let (version, hooks) = match &report.outcome {
        Outcome::Attached { version } => (version.clone(), AgentHooks::Attached),
        Outcome::TooOld { version } => {
            (Some(version.clone()), AgentHooks::TooOld { minimum: report.agent.minimum_version() })
        }
        Outcome::VersionUnreadable => (None, AgentHooks::Unreadable),
        Outcome::Failed(error) => (None, AgentHooks::Failed { detail: error.to_string() }),
    };
    InstalledAgent {
        name: report.agent.name().to_string(),
        path: on_path(report.agent, shims).map(WirePath::new),
        version,
        hooks,
    }
}

/// The CLI on the daemon's `PATH`, past molf's own shims — this daemon's,
/// and another molf's when this one was started from a terminal of it:
/// a shim directory sits next to the `molf-hook` link of its runtime.
fn on_path(agent: Agent, shims: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let hook = format!("molf-hook{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&path)
        .filter(|dir| dir != shims && !dir.parent().is_some_and(|runtime| runtime.join(&hook).exists()))
        .flat_map(|dir| candidates(&dir, agent.name()))
        .find(|candidate| is_executable(candidate))
}

/// The names a CLI may have in a directory: itself on Unix; on Windows
/// each extension `PATHEXT` allows, as `cmd.exe` would look.
fn candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    #[cfg(unix)]
    return vec![dir.join(name)];
    #[cfg(windows)]
    std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(|ext| dir.join(format!("{name}{}", ext.to_ascii_lowercase())))
        .collect()
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    return {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    };
    #[cfg(windows)]
    path.is_file()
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
