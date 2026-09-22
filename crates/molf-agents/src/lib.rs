//! Agent integration for the daemon (DM15): the two built-in adapters, Claude
//! Code and Codex.
//!
//! The pieces, in the order an event travels:
//!
//! 1. [`install`] puts a **shim** per CLI into a directory the daemon places
//!    first in every pty's `PATH`. Typing `claude` runs the shim, which finds
//!    the real `claude`, adds molf's hooks *for that run only* and `exec`s it.
//!    Nothing of the user's is edited (D17, P22, P23).
//! 2. The CLI runs **`molf-hook <agent> <event>`** on its events. The hook is
//!    dumb: it wraps the CLI's JSON with the address it finds in its
//!    environment and writes one line to the socket.
//! 3. [`listen`] reads those lines and hands the daemon [`HookEvent`]s. The
//!    translation from a CLI's event to a [`Signal`] happens here, in the
//!    adapter, so everything that knows about a particular CLI is in one crate
//!    on one side of the socket.
//!
//! An event is addressed by session, incarnation (which pty of that session)
//! and run (which launch of the agent). The shim makes up a fresh run id for
//! every launch, so a hook of an agent that is already gone — they do arrive
//! late — cannot be mistaken for the agent that replaced it. This crate only
//! carries the address; comparing it with what is current is the daemon's job,
//! as is every rule about what a signal does to a session's state.
//!
//! Where a CLI has no trustworthy event for a state, nothing is reported for
//! it and the daemon shows presence or `unknown` (P35). The gaps are listed in
//! each adapter's module.

mod adapter;
mod claude;
mod codex;
mod files;
mod listen;
mod quote;
mod shim;
mod version;

use std::{
    ffi::OsStr,
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub use listen::{ListenerHandle, ListenerStats, listen};

use adapter::Adapter;
use version::Version;

/// What an agent's hook said, in molf's terms.
///
/// These are observations, not states: the daemon's reducer owns the states
/// (P21), their hysteresis and "seen" (P36).
#[derive(Debug, Clone, PartialEq)]
pub enum Signal {
    /// The agent is up, or has begun a new conversation; no turn is running.
    Started,
    /// The user submitted a prompt. `text` is its beginning only, kept so the
    /// daemon can name the session after the first words (DM16). It is what the
    /// user typed: never log it.
    Prompt { text: String },
    /// A turn is running.
    Working,
    /// The agent stopped for a human: a permission, a question. `what` is the
    /// CLI's own word for the reason — a tool name, a notification kind — and
    /// is data for diagnostics, not text to display.
    Waiting { what: String },
    /// The turn ended by itself.
    Done,
    /// No turn is running and none has just finished: the turn was interrupted,
    /// or the agent reports sitting at its prompt. It must not replace `Done` —
    /// a finished turn stays finished until seen — but it does end `Working`.
    Idle,
    /// The agent is exiting. Not the shell's exit: the pty lives on (DM15).
    Ended,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HookEvent {
    pub session: u64,
    pub incarnation: u32,
    /// `"claude"` or `"codex"`.
    pub agent: String,
    /// The launch this event belongs to, as made up by the shim. Opaque except
    /// for [`run_pid`].
    pub run: String,
    pub signal: Signal,
}

/// The pid of the agent process a run id was made for. The shim `exec`s the
/// CLI, so its own pid is the agent's; the daemon can use it to notice an agent
/// that died without saying `Ended`.
pub fn run_pid(run: &str) -> Option<u32> {
    run.split('-').next()?.parse().ok()
}

/// One CLI event into signals, by the named adapter's rules. [`listen`] does
/// this for every line; it is public for the daemon's own tests.
pub fn translate(agent: &str, event: &str, payload: &serde_json::Value) -> Vec<Signal> {
    adapter::by_name(agent)
        .map(|adapter| adapter.translate(event, payload))
        .unwrap_or_default()
}

pub struct Installed {
    /// Extra environment for every pty. Empty today: the shims carry the paths
    /// they need, so a session needs nothing beyond what the daemon already
    /// sets — `MOLF_SOCKET`, `MOLF_SESSION`, `MOLF_INCARNATION`, and
    /// `shim_dir` first in `PATH`.
    pub env: Vec<(String, String)>,
    pub adapters: Vec<AdapterInfo>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AdapterInfo {
    pub name: &'static str,
    /// As the CLI prints it, e.g. `0.155.0-alpha.9.2`. It is the version of the
    /// executable on the *daemon's* `PATH`; a shell's startup files may put
    /// another one in front, which is why a CLI that was not found still gets
    /// its shim.
    pub version: Option<String>,
    /// Whether the shim is installed, i.e. whether this CLI will be given hooks.
    pub supported: bool,
    pub note: Option<AdapterNote>,
}

/// A code, never a sentence: the daemon produces no user-facing text.
#[derive(Debug, Clone, PartialEq)]
pub enum AdapterNote {
    /// Not on the daemon's `PATH`. The shim is installed anyway.
    NotFound,
    /// Found, but `--version` gave nothing readable. No shim: flags handed to a
    /// CLI too old to know them would stop it from starting.
    VersionUnreadable,
    /// Older than the adapter's mechanism. No shim, for the same reason.
    TooOld { minimum: String },
    /// Codex runs hooks only after the user has accepted them in Codex's own
    /// "Hooks need review" dialog. Until then the session shows presence only.
    NeedsReviewInCli,
}

/// The name of the link to `molf-hook` inside `runtime_dir`. Hooks name this
/// path and not the binary's real one, so that a hook's definition — which
/// Codex hashes to remember that the user trusted it — survives an update that
/// moves the binary.
const HOOK_LINK: &str = "molf-hook";

/// Writes a shim per supported CLI into `shim_dir` and the adapters' own files
/// into `runtime_dir`. Idempotent, and touches only files whose content would
/// change — a shim may be executing while this runs.
pub fn install(shim_dir: &Path, runtime_dir: &Path, hook_bin: &Path) -> io::Result<Installed> {
    install_with_path(
        shim_dir,
        runtime_dir,
        hook_bin,
        &std::env::var_os("PATH").unwrap_or_default(),
    )
}

/// [`install`], looking for the CLIs on `path` instead of this process's
/// `PATH`. Only version detection reads it; a shim always searches the `PATH`
/// of the terminal it runs in.
pub fn install_with_path(shim_dir: &Path, runtime_dir: &Path, hook_bin: &Path, path: &OsStr) -> io::Result<Installed> {
    std::fs::create_dir_all(shim_dir)?;
    std::fs::create_dir_all(runtime_dir)?;
    let hook = runtime_dir.join(HOOK_LINK);
    files::link_if_changed(&hook, &std::path::absolute(hook_bin)?)?;

    // `--version` of a node-based CLI is not instant, and the daemon is
    // starting: ask both at once.
    let detected: Vec<Detected> = std::thread::scope(|scope| {
        let asking: Vec<_> = adapter::ALL
            .iter()
            .map(|adapter| scope.spawn(|| detect(*adapter, shim_dir, path)))
            .collect();
        asking
            .into_iter()
            .map(|thread| thread.join().unwrap_or(Detected::Unreadable))
            .collect()
    });

    let mut adapters = Vec::new();
    for (adapter, detected) in adapter::ALL.iter().zip(detected) {
        let (version, note) = match detected {
            Detected::NotFound => (None, Some(AdapterNote::NotFound)),
            Detected::Unreadable => (None, Some(AdapterNote::VersionUnreadable)),
            Detected::Version(version, shown) if version < adapter.minimum() => {
                let [major, minor, patch] = adapter.minimum().0;
                (
                    Some(shown),
                    Some(AdapterNote::TooOld {
                        minimum: format!("{major}.{minor}.{patch}"),
                    }),
                )
            }
            Detected::Version(_, shown) => (Some(shown), None),
        };
        let supported = matches!(note, None | Some(AdapterNote::NotFound));
        let shim_path = shim_dir.join(adapter.name());
        if supported {
            let launch = adapter.prepare(runtime_dir, &hook)?;
            let script = shim::script(&shim::Shim {
                name: adapter.name(),
                inject: &launch.inject,
                needs_file: launch.needs_file.as_deref(),
                stand_aside: launch.stand_aside,
            });
            files::write_if_changed(&shim_path, script.as_bytes(), 0o755)?;
        } else {
            remove(*adapter, &shim_path, runtime_dir)?;
        }
        let note = match note {
            None if adapter.name() == "codex" => Some(AdapterNote::NeedsReviewInCli),
            note => note,
        };
        adapters.push(AdapterInfo {
            name: adapter.name(),
            version,
            supported,
            note,
        });
    }
    Ok(Installed {
        env: Vec::new(),
        adapters,
    })
}

/// Removes everything [`install`] wrote. Running agents are not disturbed:
/// they hold their hooks in argv and keep reporting to the socket while it
/// lives.
pub fn uninstall(shim_dir: &Path, runtime_dir: &Path) -> io::Result<()> {
    for adapter in adapter::ALL {
        remove(adapter, &shim_dir.join(adapter.name()), runtime_dir)?;
    }
    files::remove_if_present(&runtime_dir.join(HOOK_LINK))
}

fn remove(adapter: &dyn Adapter, shim_path: &Path, runtime_dir: &Path) -> io::Result<()> {
    files::remove_if_present(shim_path)?;
    adapter
        .files(runtime_dir)
        .iter()
        .try_for_each(|file| files::remove_if_present(file))
}

enum Detected {
    NotFound,
    Unreadable,
    Version(Version, String),
}

fn detect(adapter: &dyn Adapter, shim_dir: &Path, path: &OsStr) -> Detected {
    let Some(real) = find_real(adapter.name(), shim_dir, path) else {
        return Detected::NotFound;
    };
    match version::ask(&real).as_deref().and_then(Version::find) {
        Some((version, shown)) => Detected::Version(version, shown),
        None => Detected::Unreadable,
    }
}

/// The first executable of that name on `path` that is not our own shim — the
/// same search the shim does, for the same reason.
fn find_real(name: &str, shim_dir: &Path, path: &OsStr) -> Option<PathBuf> {
    let ours = std::fs::metadata(shim_dir.join(name))
        .ok()
        .map(|meta| (meta.dev(), meta.ino()));
    std::env::split_paths(path).map(|dir| dir.join(name)).find(|candidate| {
        std::fs::metadata(candidate)
            .is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0 && Some((meta.dev(), meta.ino())) != ours)
    })
}

#[cfg(test)]
mod shim_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_id_gives_back_the_agents_pid() {
        assert_eq!(run_pid("4711-1726740000"), Some(4711));
        assert_eq!(run_pid("4711-"), Some(4711));
        assert_eq!(run_pid(""), None);
        assert_eq!(run_pid("x-1"), None);
    }

    #[test]
    fn an_unknown_agent_says_nothing() {
        assert_eq!(translate("aider", "Stop", &serde_json::Value::Null), vec![]);
    }
}
