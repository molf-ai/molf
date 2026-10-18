//! The TCP ports a session's processes listen on (D330): what a window
//! shows on the session's row and forwards over its `ssh` (D331).
//!
//! On Linux from `/proc` (`linux`): the listening sockets of
//! `/proc/net/tcp` and `tcp6` by inode, and the processes of each session
//! holding one of those inodes among their descriptors. On macOS from `ps`
//! and `lsof` (`mac`), asked about the sessions' processes only. Elsewhere
//! none.
//!
//! A process is a session's when the session's program is among its
//! ancestors, or — on Linux — when it is still in the session's kernel
//! session: a server started with `&` and left behind by its shell is
//! reparented, not moved. One that left with `setsid` (a daemon of its own,
//! pm2) is nobody's.
//!
//! Only ports reachable through loopback count — bound to `127.0.0.1`,
//! `::1` or every address — since `localhost` is what a browser and a
//! forward reach them by; and none of the kernel's own range for ports it
//! picks: a server bound to port 0 (an MCP server, a test, an OAuth
//! callback) is nobody's address to type.

mod linux;
mod mac;

use std::collections::{HashMap, HashSet};

use molf_proto::SessionId;

/// Each session's ports, lowest first; a session without any is left out.
pub type Found = HashMap<SessionId, Vec<u16>>;

/// A process as the tree is built from: its id, its parent's, and the
/// kernel session it is in (none where the system does not say).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub session: Option<u32>,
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
    /// The ports of each session of `leaders` — its id and its program's
    /// pid. `None`: nothing opened or closed a port since the last look,
    /// and what that look found stands.
    #[cfg(target_os = "linux")]
    pub fn look(&mut self, leaders: &[(SessionId, u32)]) -> Option<Found> {
        let listening = linux::listening();
        let mut inodes: Vec<u64> = listening.keys().copied().collect();
        inodes.sort_unstable();
        if self.last.as_ref() == Some(&inodes) {
            return None;
        }
        self.last = Some(inodes);
        if listening.is_empty() {
            return Some(Found::new());
        }
        let owners = owners(&linux::processes(), leaders);
        Some(linux::attribute(&owners, &listening))
    }

    #[cfg(target_os = "macos")]
    pub fn look(&mut self, leaders: &[(SessionId, u32)]) -> Option<Found> {
        Some(mac::look(leaders))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn look(&mut self, _leaders: &[(SessionId, u32)]) -> Option<Found> {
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
pub(crate) fn tidy(found: HashMap<SessionId, Vec<u16>>, picked: Option<(u16, u16)>) -> Found {
    found
        .into_iter()
        .filter_map(|(session, mut ports)| {
            ports.retain(|port| picked.is_none_or(|(low, high)| !(low..=high).contains(port)));
            ports.sort_unstable();
            ports.dedup();
            (!ports.is_empty()).then_some((session, ports))
        })
        .collect()
}

#[cfg(test)]
mod tests;
