//! The TCP ports a session's processes listen on (D330): what a window
//! shows on the session's row and forwards over its `ssh` (D331).
//!
//! On Linux from `/proc` (`linux`): the listening sockets of
//! `/proc/net/tcp` and `tcp6` by inode, and the processes of each session
//! holding one of those inodes among their descriptors. On macOS from `ps`
//! and `lsof` (`mac`). Elsewhere none.
//!
//! A process is a session's when the session's program is among its
//! ancestors, or — on Linux — when it is still in the session's kernel
//! session: a server started with `&` and left behind by its shell is
//! reparented, not moved. An otherwise unowned listener of the same user
//! falls back to the most specific session cwd (D420).
//!
//! Only ports reachable through loopback count — bound to `127.0.0.1`,
//! `::1` or every address — since `localhost` is what a browser and a
//! forward reach them by; and none of the kernel's own range for ports it
//! picks: a server bound to port 0 (an MCP server, a test, an OAuth
//! callback) is nobody's address to type.
//!
//! What listens on one of them is stopped by the same rule (`stop`, D430).

mod linux;
mod mac;
pub(crate) mod stop;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use molf_proto::{ListeningPort, SessionId};

/// Each session's ports, lowest first; a session without any is left out.
pub type Found = HashMap<SessionId, Vec<ListeningPort>>;

pub struct SessionRoot {
    pub id: SessionId,
    pub pid: Option<u32>,
    pub cwd: PathBuf,
    pub active: u64,
}

/// Paths compare by components: `/work/app` must not claim `/work/apple`.
pub(crate) fn cwd_owner(cwd: &Path, sessions: &[SessionRoot]) -> Option<SessionId> {
    sessions
        .iter()
        .filter(|s| s.cwd.is_absolute() && cwd.starts_with(&s.cwd))
        .max_by_key(|s| (s.cwd.components().count(), s.active, s.id))
        .map(|s| s.id)
}

fn leaders(sessions: &[SessionRoot]) -> Vec<(SessionId, u32)> {
    sessions.iter().filter_map(|s| Some((s.id, s.pid?))).collect()
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// A process as the tree is built from: its id, its parent's, the kernel
/// session it is in (none where the system does not say), and its process
/// group — what stopping a port signals whole when it may (D430).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub session: Option<u32>,
    pub group: Option<u32>,
}

/// What the last look saw, so that the next one stops early when nothing
/// listens differently.
#[derive(Default)]
pub struct Ports {
    /// The inodes of every listening socket at the last look (Linux).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    last: Option<Vec<u64>>,
}

impl Ports {
    /// Output can reuse an unchanged socket table. The periodic refresh
    /// must also notice reparenting, cwd changes and activity ties without
    /// a socket opening or closing.
    #[cfg(target_os = "linux")]
    pub fn look(&mut self, sessions: &[SessionRoot], refresh: bool) -> Option<Found> {
        self.look_in(Path::new("/proc"), sessions, refresh, uid())
    }

    #[cfg(target_os = "linux")]
    fn look_in(&mut self, root: &Path, sessions: &[SessionRoot], refresh: bool, uid: u32) -> Option<Found> {
        let listening = linux::listening(root);
        let mut inodes: Vec<u64> = listening.keys().copied().collect();
        inodes.sort_unstable();
        if !refresh && self.last.as_ref() == Some(&inodes) {
            return None;
        }
        self.last = Some(inodes);
        if listening.is_empty() {
            return Some(Found::new());
        }
        Some(linux::attribute(root, sessions, &listening, uid))
    }

    #[cfg(target_os = "macos")]
    pub fn look(&mut self, sessions: &[SessionRoot], _refresh: bool) -> Option<Found> {
        Some(mac::look(sessions))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn look(&mut self, _sessions: &[SessionRoot], _refresh: bool) -> Option<Found> {
        None
    }
}

/// Which session each process of `processes` is, by its ancestors — the
/// nearest session program up its chain — or by the kernel session it is
/// in. A process of no session is left out.
pub(crate) fn owners(processes: &[Process], leaders: &[(SessionId, u32)]) -> HashMap<u32, SessionId> {
    let by_leader: HashMap<u32, SessionId> = leaders.iter().map(|(session, pid)| (*pid, *session)).collect();
    let parent: HashMap<u32, u32> = processes.iter().map(|p| (p.pid, p.ppid)).collect();
    let mut owners = HashMap::new();
    for process in processes {
        let mut seen = HashSet::new();
        let mut at = process.pid;
        // Bounded by what was already walked: a loop in a list read while
        // processes came and went must not hang the look.
        let by_ancestor = loop {
            if let Some(session) = by_leader.get(&at) {
                break Some(*session);
            }
            match parent.get(&at) {
                Some(&up) if up > 1 && seen.insert(at) => at = up,
                _ => break None,
            }
        };
        let by_session = || process.session.and_then(|sid| by_leader.get(&sid).copied());
        if let Some(session) = by_ancestor.or_else(by_session) {
            owners.insert(process.pid, session);
        }
    }
    owners
}

/// Ports gathered per session: sorted, each once, the kernel's own range
/// left out.
pub(crate) fn tidy(found: Found, picked: Option<(u16, u16)>) -> Found {
    found
        .into_iter()
        .filter_map(|(session, mut ports)| {
            ports.retain(|p| picked.is_none_or(|(low, high)| !(low..=high).contains(&p.port)));
            // A directly owned socket on the same port is stronger evidence.
            ports.sort_unstable_by_key(|p| (p.port, p.detached));
            ports.dedup_by_key(|p| p.port);
            (!ports.is_empty()).then_some((session, ports))
        })
        .collect()
}

#[cfg(test)]
mod tests;
