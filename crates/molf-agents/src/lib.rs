//! Agent integration for the daemon (DM15): the two built-in adapters, Claude
//! Code and Codex.
//!
//! The pieces, in the order an event travels:
//!
//! 1. [`install`] puts a **shim** per CLI into a directory the daemon places
//!    first in every pty's `PATH`. Typing `claude` runs the shim, which finds
//!    the real `claude`, adds molf's hooks *for that run only* and `exec`s it.
//!    Nothing of the user's is edited (D17, P22, P23).
//! 2. The CLI runs **`molf-hook <agent> <event>`** on its events — the
//!    server's binary under that name, which calls [`hook::run`]. The hook is
//!    dumb: it sends the address it finds in its environment and then the
//!    CLI's JSON, one connection per event.
//! 3. [`listen`] reads those events and hands the daemon [`HookEvent`]s. The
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
pub mod hook;
mod listen;
mod quote;
mod shim;
mod version;

use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

pub use listen::{ListenerHandle, listen};

pub use adapter::Agent;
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
    pub agent: Agent,
    /// The launch this event belongs to, as made up by the shim. Opaque except
    /// for [`run_pid`].
    pub run: String,
    pub signal: Signal,
}

/// The pid of the agent process a run id was made for. The shim `exec`s the
/// CLI, so its own pid is the agent's; the daemon can use it to notice an agent
/// that died without saying `Ended`. On Windows there is no `exec`: it is the
/// shim's pid, and the shim lives exactly as long as the agent it waits for
/// (plan/windows.md, D270).
pub fn run_pid(run: &str) -> Option<u32> {
    run.split('-').next()?.parse().ok()
}

/// What became of one CLI's adapter when it was installed.
#[derive(Debug)]
pub enum Outcome {
    /// The shim is in place and the CLI will be given hooks. `version` is what
    /// the CLI on the *daemon's* `PATH` printed, e.g. `0.155.0-alpha.9.2`, and
    /// `None` when there is none: a shell's startup files may put a CLI on the
    /// terminal's `PATH` that the daemon never sees, so a CLI not found still
    /// gets its shim.
    Attached { version: Option<String> },
    /// Older than the adapter's mechanism. The shim is removed again: flags
    /// handed to a CLI too old to know them would stop it from starting.
    TooOld { version: String },
    /// Found, but `--version` gave nothing readable in time. The shim is
    /// removed, for the same reason.
    VersionUnreadable,
    /// Its files could not be written or removed. Only this adapter is
    /// affected.
    Failed(io::Error),
}

#[derive(Debug)]
pub struct Report {
    pub agent: Agent,
    pub outcome: Outcome,
}

/// A line for the daemon's log, meant for a developer; nothing a person using
/// molf reads is produced here.
impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.agent.name();
        match &self.outcome {
            Outcome::Attached { version } => {
                match version {
                    Some(version) => write!(f, "agent adapter {name}: {version}, hooks attached")?,
                    None => write!(f, "agent adapter {name}: not on the daemon's PATH, hooks attached anyway")?,
                }
                if self.agent == Agent::Codex {
                    // Until then the session shows presence only (S9).
                    write!(f, "; Codex runs them once the user accepts its hook review")?;
                }
                Ok(())
            }
            Outcome::TooOld { version } => {
                write!(f, "agent adapter {name}: {version} is older than {}, no hooks", self.agent.minimum())
            }
            Outcome::VersionUnreadable => write!(f, "agent adapter {name}: --version unreadable, no hooks"),
            Outcome::Failed(error) => write!(f, "agent adapter {name}: not installed: {error}"),
        }
    }
}

/// The name of the link to `molf-hook` inside `runtime_dir`. Hooks name this
/// path and not the binary's real one, so that a hook's definition — which
/// Codex hashes to remember that the user trusted it — survives an update that
/// moves the binary. On Windows it is a hard link (a symlink needs Developer
/// Mode), or a copy where the two are on different volumes.
#[cfg(unix)]
const HOOK_LINK: &str = "molf-hook";
#[cfg(windows)]
const HOOK_LINK: &str = "molf-hook.exe";

/// The shim on Windows: a small program of its own beside `molf-server.exe`
/// (D270), copied under each CLI's name. What a copy adds to a launch it
/// reads from a file beside itself (`shim::config`).
#[cfg(windows)]
pub const SHIM_BIN: &str = "molf-shim.exe";

/// Writes a shim per CLI into `shim_dir` and the adapters' own files into
/// `runtime_dir`, then returns at once. Idempotent, and touches only files
/// whose content would change — a shim may be executing while this runs.
///
/// Which CLI is too old for its adapter is found out afterwards, on a thread
/// of its own: asking a node-based CLI for `--version` takes a while, and the
/// daemon is starting. A shim found unsuitable is removed again, and
/// `detected` is called with what became of each adapter. Until then a CLI
/// too old would be handed flags it does not know — for the second it takes,
/// in a terminal nobody has typed into yet.
///
/// An error is what both adapters need and did not get: the directories, the
/// link to the hook.
pub fn install(
    shim_dir: &Path,
    runtime_dir: &Path,
    hook_bin: &Path,
    detected: impl FnOnce(Vec<Report>) + Send + 'static,
) -> io::Result<()> {
    install_with_path(shim_dir, runtime_dir, hook_bin, std::env::var_os("PATH").unwrap_or_default(), detected)
}

/// [`install`], looking for the CLIs on `path` instead of this process's
/// `PATH`. Only version detection reads it; a shim always searches the `PATH`
/// of the terminal it runs in.
pub fn install_with_path(
    shim_dir: &Path,
    runtime_dir: &Path,
    hook_bin: &Path,
    path: OsString,
    detected: impl FnOnce(Vec<Report>) + Send + 'static,
) -> io::Result<()> {
    std::fs::create_dir_all(shim_dir)?;
    std::fs::create_dir_all(runtime_dir)?;
    let hook = runtime_dir.join(HOOK_LINK);
    files::link_if_changed(&hook, &std::path::absolute(hook_bin)?)?;

    let (attached, generation) = {
        let mut generations = GENERATIONS.lock().unwrap();
        let generation = generations.entry(shim_dir.to_path_buf()).or_default();
        *generation += 1;
        (Agent::ALL.map(|agent| (agent, attach(agent, shim_dir, runtime_dir, &hook, hook_bin))), *generation)
    };
    let (shim_dir, runtime_dir) = (shim_dir.to_path_buf(), runtime_dir.to_path_buf());
    std::thread::Builder::new().name("agent-versions".into()).spawn(move || {
        // Both at once: each may take up to the deadline.
        let reports = std::thread::scope(|scope| {
            let asking = attached.map(|(agent, result)| {
                let (shim_dir, runtime_dir, path) = (&shim_dir, &runtime_dir, &path);
                let checking = scope.spawn(move || match result {
                    Ok(()) => check(agent, shim_dir, runtime_dir, path, generation),
                    Err(error) => Outcome::Failed(error),
                });
                (agent, checking)
            });
            asking.map(|(agent, checking)| Report {
                agent,
                outcome: checking.join().unwrap_or(Outcome::VersionUnreadable),
            })
        });
        detected(reports.into());
    })?;
    Ok(())
}

/// Which [`install`] of each shim directory is the newest in this process.
/// A version check takes up to its deadline, and one begun by an earlier
/// install must not remove a shim a later install wrote in the meantime —
/// for a CLI the later one found new enough. Writing the shims and removing
/// one both happen under this lock, so the comparison cannot go stale
/// between the look and the removal.
static GENERATIONS: LazyLock<Mutex<HashMap<PathBuf, u64>>> = LazyLock::new(Default::default);

/// The shim's file in `shim_dir`: the CLI's own name, with `.exe` on Windows.
fn shim_path(agent: Agent, shim_dir: &Path) -> PathBuf {
    shim_dir.join(format!("{}{}", agent.name(), std::env::consts::EXE_SUFFIX))
}

/// The adapter's own file and its shim. A failure leaves no shim behind: an
/// old one would hand the CLI hooks that nothing maintains.
/// `hook_bin` is `molf-server` itself, whose directory has the Windows shim.
fn attach(agent: Agent, shim_dir: &Path, runtime_dir: &Path, hook: &Path, hook_bin: &Path) -> io::Result<()> {
    #[cfg(unix)]
    let _ = hook_bin;
    let shim_path = shim_path(agent, shim_dir);
    let written = (|| {
        let injection = agent.prepare(runtime_dir, hook)?;
        let needs_file = agent.file(runtime_dir);
        let shim = shim::Shim {
            name: agent.name(),
            inject: &injection.words,
            needs_file: needs_file.as_deref().map(adapter::utf8).transpose()?,
            stand_aside: injection.stand_aside,
        };
        #[cfg(unix)]
        return files::write_if_changed(&shim_path, shim::script(&shim).as_bytes(), 0o755);
        #[cfg(windows)]
        {
            // The program beside the daemon's, its settings beside the copy.
            let program = std::path::absolute(hook_bin)?.with_file_name(SHIM_BIN);
            if !program.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{SHIM_BIN} is not beside {}", hook_bin.display()),
                ));
            }
            files::write_if_changed(&shim::config_path(&shim_path), shim::config(&shim).as_bytes(), 0o644)?;
            files::copy_if_changed(&shim_path, &program)
        }
    })();
    if written.is_err() {
        let _ = remove(agent, &shim_path, runtime_dir);
    }
    written
}

/// Whether the CLI on `path` is new enough for the shim already installed;
/// removes the shim if it is not, unless a later install than `generation`
/// has taken the directory over: then the shim is that install's to judge.
fn check(agent: Agent, shim_dir: &Path, runtime_dir: &Path, path: &OsStr, generation: u64) -> Outcome {
    let Some(real) = find_real(agent.name(), shim_dir, path) else {
        return Outcome::Attached { version: None };
    };
    let outcome = match version::ask(&real).as_deref().and_then(Version::find) {
        Some((version, shown)) if version >= agent.minimum() => return Outcome::Attached { version: Some(shown) },
        Some((_, shown)) => Outcome::TooOld { version: shown },
        None => Outcome::VersionUnreadable,
    };
    let generations = GENERATIONS.lock().unwrap();
    if generations.get(shim_dir) != Some(&generation) {
        return outcome;
    }
    match remove(agent, &shim_path(agent, shim_dir), runtime_dir) {
        Ok(()) => outcome,
        Err(error) => Outcome::Failed(error),
    }
}

/// Removes everything [`install`] wrote. Running agents are not disturbed:
/// they hold their hooks in argv and keep reporting to the socket while it
/// lives.
pub fn uninstall(shim_dir: &Path, runtime_dir: &Path) -> io::Result<()> {
    for agent in Agent::ALL {
        remove(agent, &shim_path(agent, shim_dir), runtime_dir)?;
    }
    files::remove_if_present(&runtime_dir.join(HOOK_LINK))
}

fn remove(agent: Agent, shim_path: &Path, runtime_dir: &Path) -> io::Result<()> {
    files::remove_if_present(shim_path)?;
    #[cfg(windows)]
    files::remove_if_present(&shim::config_path(shim_path))?;
    agent.file(runtime_dir).map_or(Ok(()), |file| files::remove_if_present(&file))
}

/// The first executable of that name on `path` that is not our own shim — the
/// same search the shim does, for the same reason, empty entries skipped as
/// the shim skips them.
#[cfg(unix)]
fn find_real(name: &str, shim_dir: &Path, path: &OsStr) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let ours = std::fs::metadata(shim_dir.join(name)).ok().map(|meta| (meta.dev(), meta.ino()));
    std::env::split_paths(path).filter(|dir| !dir.as_os_str().is_empty()).map(|dir| dir.join(name)).find(|candidate| {
        std::fs::metadata(candidate)
            .is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0 && Some((meta.dev(), meta.ino())) != ours)
    })
}

/// On Windows: every name `PATHEXT` allows in every directory of `path`, in
/// that order, as `cmd.exe` searches — `claude.exe`, then `claude.cmd` that
/// npm writes — and never one in the shim directory itself.
#[cfg(windows)]
fn find_real(name: &str, shim_dir: &Path, path: &OsStr) -> Option<PathBuf> {
    let ours = std::fs::canonicalize(shim_dir).ok();
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .filter(|dir| ours.is_none() || std::fs::canonicalize(dir).ok() != ours)
        .flat_map(|dir| {
            extensions
                .split(';')
                .filter(|ext| !ext.is_empty())
                .map(|ext| dir.join(format!("{name}{}", ext.to_ascii_lowercase())))
                .collect::<Vec<_>>()
        })
        .find(|candidate| candidate.is_file())
}

#[cfg(all(test, unix))]
mod busy;
#[cfg(all(test, unix))]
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
}
