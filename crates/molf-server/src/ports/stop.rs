//! Stopping what listens on a session's port (D432): the × on its chip.
//!
//! Who listens is found as the scan finds it (D330, D420) — the same rule,
//! read afresh — so nothing the chip did not stand for is touched: not a
//! process of another session, of nobody, of another user. What is
//! signalled is the listener's process group when the whole group is the
//! session's and holds nothing that must live: a job started from a shell,
//! or a detached server with a group of its own, goes whole, and a parent
//! such as `next dev` does not start its worker again. Otherwise the
//! listener alone. Never the session's program, its agent, the daemon, or
//! anything they run under: a listener among those is refused, since
//! stopping it is stopping the session.
//!
//! SIGTERM first; what still listens after the grace (`Timing::port_grace`,
//! three seconds) gets SIGKILL — only when the same process still holds the
//! port, so a server that left and a new one in its place are not
//! confused. Every target is signalled even when the system refuses one:
//! the rest are still waited for and killed, and the refusal is said at
//! the end.

#![cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]

use std::collections::{HashMap, HashSet};

use molf_proto::{CallError, PortFailure, SessionId};

use super::{Process, SessionRoot};

/// How long a port may take to be let go of after SIGKILL.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const AFTER_KILL: std::time::Duration = std::time::Duration::from_secs(1);

/// How often the port is looked at while it is waited for.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// Who holds a port for a session, as one look saw it.
#[derive(Debug, Default)]
pub(crate) struct Holders {
    /// Every process the look read, with its group.
    pub processes: Vec<Process>,
    /// The session's processes with a listening socket of the port.
    pub listeners: Vec<u32>,
    /// Of the listeners and of the members of their groups, those that are
    /// the session's.
    pub mine: HashSet<u32>,
    /// What the same are called.
    pub names: HashMap<u32, String>,
}

/// What a signal goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// A process group, by its id.
    Group(u32),
    Process(u32),
}

/// `seeds` and every one's ancestors, as far as `processes` says: what must
/// not be signalled. The first process (`init`) is nobody's to stop and is
/// left out of the walk.
pub(crate) fn with_ancestors(seeds: impl IntoIterator<Item = u32>, processes: &[Process]) -> HashSet<u32> {
    let parent: HashMap<u32, u32> = processes.iter().map(|p| (p.pid, p.ppid)).collect();
    let mut kept = HashSet::new();
    for seed in seeds {
        let mut at = seed;
        // A pid kept already has its ancestors kept: the walk ends there —
        // and a loop in a table read while processes came and went ends too.
        while at > 1 && kept.insert(at) {
            match parent.get(&at) {
                Some(&up) => at = up,
                None => break,
            }
        }
    }
    kept
}

/// What to signal for each of `listeners`, the session's processes holding
/// the port, or why nothing may be. `mine` says whether a process is the
/// session's by the scan's rule; `kept` is what must live
/// ([`with_ancestors`]).
pub(crate) fn plan(
    listeners: &[u32],
    processes: &[Process],
    mine: impl Fn(u32) -> bool,
    kept: &HashSet<u32>,
) -> Result<Vec<(u32, Target)>, PortFailure> {
    if listeners.is_empty() {
        return Err(PortFailure::NotListening);
    }
    if listeners.iter().any(|pid| kept.contains(pid)) {
        return Err(PortFailure::OwnProcess);
    }
    let group_of = |pid: u32| processes.iter().find(|p| p.pid == pid).and_then(|p| p.group);
    Ok(listeners
        .iter()
        .map(|&pid| {
            // The whole group only when every member of it is the
            // session's and none must live: a job's group in a shell
            // without job control is the shell's own.
            let whole = group_of(pid).filter(|&group| {
                group > 1
                    && !kept.contains(&group)
                    && processes
                        .iter()
                        .filter(|p| p.group == Some(group))
                        .all(|p| mine(p.pid) && !kept.contains(&p.pid))
            });
            (pid, whole.map_or(Target::Process(pid), Target::Group))
        })
        .collect())
}

/// Whether a program of this name is an agent's (D432): kept whatever its
/// hooks said, since a run the daemon never heard of still must not be
/// stopped with a server it started.
pub(crate) fn is_agent(name: &str) -> bool {
    molf_agents::Agent::ALL.iter().any(|agent| agent.name() == name)
}

/// Stops what listens on `port` for `session` (D432): SIGTERM to each
/// target, up to `grace` for the port to be let go of, SIGKILL to the
/// target of a listener that still holds it, and a moment more. `spared`
/// are the processes that must live — every session's program and agent;
/// the daemon is added here.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn stop(
    session: SessionId,
    port: u16,
    sessions: &[SessionRoot],
    spared: &[u32],
    grace: std::time::Duration,
) -> Result<(), CallError> {
    let uid = super::uid();
    let found = holders(sessions, session, port, uid);
    let agents = found.names.iter().filter(|(_, name)| is_agent(name)).map(|(pid, _)| *pid);
    let seeds: Vec<u32> = spared.iter().copied().chain(agents).chain([std::process::id()]).collect();
    let kept = with_ancestors(seeds, &found.processes);
    let targets = match plan(&found.listeners, &found.processes, |pid| found.mine.contains(&pid), &kept) {
        Ok(targets) => targets,
        Err(failure) => {
            tracing::info!(%session, port, ?failure, "nothing stopped");
            return Err(CallError::port(failure));
        }
    };
    tracing::info!(%session, port, ?targets, "stopping what listens");
    let (signalled, refused) = send(&targets, libc::SIGTERM);
    let settled = settle(session, port, signalled, grace, uid);
    // A target never signalled is said first: those that were may well
    // have left, and the one that stays is the one to tell of.
    match refused {
        Some(message) => Err(CallError::port(PortFailure::Signal { message })),
        None => settled,
    }
}

/// The signalled `targets` given `grace` to let go of the port, SIGKILL to
/// those whose listener still holds it, and [`AFTER_KILL`] more.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn settle(
    session: SessionId,
    port: u16,
    targets: Vec<(u32, Target)>,
    grace: std::time::Duration,
    uid: u32,
) -> Result<(), CallError> {
    // Not seeing the port again is not seeing it let go of: nothing is
    // killed on a guess, and the stop is not said to have worked.
    let unseen = || {
        tracing::warn!(%session, port, "the port could not be looked at again");
        CallError::port(PortFailure::Signal { message: UNSEEN.to_string() })
    };
    if targets.is_empty() {
        return Ok(());
    }
    let listeners: Vec<u32> = targets.iter().map(|(pid, _)| *pid).collect();
    let left = wait(grace, || still(port, &listeners, uid)).ok_or_else(unseen)?;
    if left.is_empty() {
        return Ok(());
    }
    tracing::info!(%session, port, ?left, "still listening after SIGTERM: SIGKILL");
    let stubborn: Vec<(u32, Target)> = targets.into_iter().filter(|(pid, _)| left.contains(pid)).collect();
    let (killed, refused) = send(&stubborn, libc::SIGKILL);
    let killed: Vec<u32> = killed.iter().map(|(pid, _)| *pid).collect();
    let survived = !killed.is_empty() && !wait(AFTER_KILL, || still(port, &killed, uid)).ok_or_else(unseen)?.is_empty();
    match (refused, survived) {
        (Some(message), _) => Err(CallError::port(PortFailure::Signal { message })),
        (None, true) => Err(CallError::port(PortFailure::Survived)),
        (None, false) => Ok(()),
    }
}

/// What a stop says when the port could not be looked at again after the
/// signal: `lsof` did not run (macOS; `/proc` is always there to read).
#[cfg(any(target_os = "linux", target_os = "macos"))]
const UNSEEN: &str = "lsof could not be run to see whether the server left";

/// No way to say who listens here: nothing is stopped.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn stop(
    _: SessionId,
    _: u16,
    _: &[SessionRoot],
    _: &[u32],
    _: std::time::Duration,
) -> Result<(), CallError> {
    Err(CallError::new(molf_proto::ErrorCode::Unsupported))
}

#[cfg(target_os = "linux")]
fn holders(sessions: &[SessionRoot], session: SessionId, port: u16, uid: u32) -> Holders {
    super::linux::holders(std::path::Path::new("/proc"), sessions, session, port, uid)
}

#[cfg(target_os = "linux")]
fn still(port: u16, pids: &[u32], _uid: u32) -> Option<Vec<u32>> {
    Some(super::linux::still(std::path::Path::new("/proc"), port, pids))
}

#[cfg(target_os = "macos")]
fn holders(sessions: &[SessionRoot], session: SessionId, port: u16, uid: u32) -> Holders {
    super::mac::holders(sessions, session, port, uid)
}

#[cfg(target_os = "macos")]
fn still(port: u16, pids: &[u32], uid: u32) -> Option<Vec<u32>> {
    super::mac::still(port, pids, uid)
}

/// `signal` to each target once: those it reached — a target gone
/// meanwhile has done what was asked — and the system's words for the
/// first it would not let us signal. One refusal does not keep the signal
/// from the rest: a server of two processes, one of them refused, still
/// has the other stopped.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn send(targets: &[(u32, Target)], signal: libc::c_int) -> (Vec<(u32, Target)>, Option<String>) {
    send_with(targets, |pid| {
        // SAFETY: a plain syscall with a pid `send_with` checked.
        if unsafe { libc::kill(pid, signal) } == 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        match error.raw_os_error() == Some(libc::ESRCH) {
            true => Ok(()),
            false => {
                tracing::warn!(pid, signal, "not signalled: {error}");
                Err(error.to_string())
            }
        }
    })
}

/// [`send`] with `kill` for the system call: `Err` with its words when it
/// was refused.
fn send_with(
    targets: &[(u32, Target)],
    mut kill: impl FnMut(i32) -> Result<(), String>,
) -> (Vec<(u32, Target)>, Option<String>) {
    let mut done: Vec<(Target, bool)> = Vec::new();
    let mut refused = None;
    for (_, target) in targets {
        if done.iter().any(|(sent, _)| sent == target) {
            continue;
        }
        // A group is a negative pid to `kill`; 0 and -1 would be this
        // process's group and every process, and `plan` never names them.
        let pid = match *target {
            Target::Group(group) => i32::try_from(group).ok().filter(|group| *group > 1).map(|group| -group),
            Target::Process(pid) => i32::try_from(pid).ok().filter(|pid| *pid > 1),
        };
        let reached = match pid.map(&mut kill) {
            Some(Err(message)) => {
                refused.get_or_insert(message);
                false
            }
            Some(Ok(())) => true,
            None => false,
        };
        done.push((*target, reached));
    }
    let reached = targets
        .iter()
        .filter(|(_, target)| done.iter().any(|(sent, reached)| sent == target && *reached))
        .copied()
        .collect();
    (reached, refused)
}

/// What `left` says is still there, looked at every [`POLL`] until it says
/// nothing or `limit` has passed; `None` as soon as it cannot say.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn wait(limit: std::time::Duration, mut left: impl FnMut() -> Option<Vec<u32>>) -> Option<Vec<u32>> {
    let end = std::time::Instant::now() + limit;
    loop {
        let now = left()?;
        if now.is_empty() || std::time::Instant::now() >= end {
            return Some(now);
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, ppid: u32, group: u32) -> Process {
        Process { pid, ppid, session: Some(100), group: Some(group) }
    }

    /// The session's shell is 100 under the daemon 50; its agent 200 runs
    /// from it in a group of its own.
    fn tree() -> Vec<Process> {
        vec![
            p(50, 1, 50),     // the daemon
            p(100, 50, 100),  // the session's shell
            p(200, 100, 200), // its agent
            p(201, 200, 200), // a server the agent started in its own group
            p(300, 100, 300), // `npm run dev`, a job of the shell
            p(301, 300, 300), // its server
            p(400, 100, 100), // `server &` without job control: the shell's group
            p(500, 1, 500),   // a detached server, its group its own
            p(501, 500, 500),
            p(600, 1, 600), // another session's or nobody's, in the same group as…
            p(601, 1, 600), // …a server of ours that joined it
        ]
    }

    fn kept() -> HashSet<u32> {
        with_ancestors([100, 200, 50], &tree())
    }

    #[test]
    fn what_must_live_is_the_spared_and_what_they_run_under() {
        let processes = [p(10, 1, 10), p(20, 10, 20), p(30, 20, 30), p(40, 41, 40), p(41, 40, 41)];
        let mut kept: Vec<u32> = with_ancestors([30, 40], &processes).into_iter().collect();
        kept.sort_unstable();
        assert_eq!(kept, [10, 20, 30, 40, 41], "up to init, not it; a loop ends");
    }

    #[test]
    fn a_job_goes_whole_and_a_server_beside_the_shell_or_the_agent_alone() {
        let tree = tree();
        let all_mine = |pid: u32| pid != 600;
        let plan = |listeners: &[u32]| plan(listeners, &tree, all_mine, &kept());
        assert_eq!(plan(&[301]), Ok(vec![(301, Target::Group(300))]), "the job, `npm` with it");
        assert_eq!(plan(&[501]), Ok(vec![(501, Target::Group(500))]), "a detached server's own group");
        assert_eq!(plan(&[400]), Ok(vec![(400, Target::Process(400))]), "the shell's group is the shell's");
        assert_eq!(plan(&[201]), Ok(vec![(201, Target::Process(201))]), "the agent's group is the agent's");
        assert_eq!(plan(&[601]), Ok(vec![(601, Target::Process(601))]), "a group with another's in it");
        assert_eq!(
            plan(&[301, 300]),
            Ok(vec![(301, Target::Group(300)), (300, Target::Group(300))]),
            "two holders of one socket, one group"
        );
    }

    #[test]
    fn the_session_s_own_and_nothing_are_refused() {
        let tree = tree();
        let plan = |listeners: &[u32]| plan(listeners, &tree, |_| true, &kept());
        assert_eq!(plan(&[]), Err(PortFailure::NotListening));
        assert_eq!(plan(&[100]), Err(PortFailure::OwnProcess), "the shell");
        assert_eq!(plan(&[200]), Err(PortFailure::OwnProcess), "the agent");
        assert_eq!(plan(&[50]), Err(PortFailure::OwnProcess), "the daemon");
        assert_eq!(plan(&[301, 200]), Err(PortFailure::OwnProcess), "one of them the agent");
    }

    /// One target the system refuses does not keep the signal from the
    /// rest; a group two listeners share is signalled once; a pid that
    /// would be every process is not signalled at all.
    #[test]
    fn every_target_is_signalled_and_the_first_refusal_kept() {
        let targets = [
            (301, Target::Group(300)),
            (300, Target::Group(300)),
            (7, Target::Process(7)),
            (8, Target::Process(8)),
            (9, Target::Process(9)),
            (1, Target::Process(1)),
        ];
        let mut asked = Vec::new();
        let (reached, refused) = send_with(&targets, |pid| {
            asked.push(pid);
            match pid {
                7 => Err("Operation not permitted".into()),
                8 => Err("a second refusal".into()),
                _ => Ok(()),
            }
        });
        assert_eq!(asked, [-300, 7, 8, 9], "each once, the group negative, init never");
        assert_eq!(reached, [(301, Target::Group(300)), (300, Target::Group(300)), (9, Target::Process(9))]);
        assert_eq!(refused.as_deref(), Some("Operation not permitted"), "the first refusal's words");
    }

    #[test]
    fn an_agent_is_known_by_its_name_too() {
        assert!(is_agent("claude") && is_agent("codex"));
        assert!(!is_agent("node") && !is_agent("claude-dev"));
    }
}
