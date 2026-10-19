//! Listening ports from `/proc` (D330). The reading of text is pure and
//! tested everywhere; the reading of files is Linux's.

#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use std::{
    collections::{HashMap, HashSet},
    net::{Ipv4Addr, Ipv6Addr},
    path::Path,
};

use molf_proto::{ListeningPort, SessionId};

use super::{Found, Process, SessionRoot, stop::Holders};

/// `/proc/net/tcp`'s number for a listening socket.
const LISTEN: &str = "0A";

/// The listening sockets of one `/proc/net/tcp` or `tcp6`, by inode, those
/// a connection to `localhost` reaches: bound to loopback or to every
/// address.
pub(crate) fn parse_net(text: &str) -> HashMap<u64, u16> {
    let mut listening = HashMap::new();
    // The first line names the columns.
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (Some(local), Some(state), Some(inode)) = (fields.get(1), fields.get(3), fields.get(9)) else { continue };
        if *state != LISTEN {
            continue;
        }
        let Some((address, port)) = local.split_once(':') else { continue };
        let (Ok(port), Ok(inode)) = (u16::from_str_radix(port, 16), inode.parse::<u64>()) else { continue };
        if inode != 0 && reachable(address) {
            listening.insert(inode, port);
        }
    }
    listening
}

/// Whether an address as `/proc/net/tcp*` writes it — hex, each 32-bit word
/// in the machine's order — is loopback or every address.
fn reachable(hex: &str) -> bool {
    let words: Option<Vec<[u8; 4]>> = (0..hex.len() / 8)
        .map(|i| u32::from_str_radix(hex.get(i * 8..i * 8 + 8)?, 16).ok().map(u32::to_le_bytes))
        .collect();
    match words.as_deref() {
        Some([v4]) => {
            let address = Ipv4Addr::from(*v4);
            address.is_loopback() || address.is_unspecified()
        }
        Some(words @ [_, _, _, _]) => {
            let bytes: Vec<u8> = words.iter().flatten().copied().collect();
            let bytes: [u8; 16] = bytes.try_into().unwrap_or_default();
            let address = Ipv6Addr::from(bytes);
            let mapped = address.to_ipv4_mapped();
            address.is_loopback()
                || address.is_unspecified()
                || mapped.is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
        }
        _ => false,
    }
}

/// `/proc/<pid>/stat`: its id, its parent's, its group and its session.
/// The name in parentheses may hold spaces and parentheses of its own; what
/// follows the last `)` is plain.
pub(crate) fn parse_stat(text: &str) -> Option<Process> {
    let (head, rest) = text.rsplit_once(')')?;
    let pid = head.split_once('(')?.0.trim().parse().ok()?;
    // state, ppid, pgrp, session
    let fields: Vec<&str> = rest.split_whitespace().take(4).collect();
    let ppid = fields.get(1)?.parse().ok()?;
    let group = fields.get(2)?.parse().ok();
    let session = fields.get(3)?.parse().ok();
    Some(Process { pid, ppid, session, group })
}

/// The inode of a descriptor that is a socket: `socket:[123]`.
pub(crate) fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
}

/// `ip_local_port_range`: the first and the last port the kernel picks.
pub(crate) fn parse_range(text: &str) -> Option<(u16, u16)> {
    let mut numbers = text.split_whitespace().map(str::parse::<u16>);
    match (numbers.next()?, numbers.next()?) {
        (Ok(low), Ok(high)) if low <= high => Some((low, high)),
        _ => None,
    }
}

/// Every listening socket reachable through loopback, IPv4 and IPv6.
#[cfg(target_os = "linux")]
pub(crate) fn listening(root: &Path) -> HashMap<u64, u16> {
    let mut all = HashMap::new();
    for file in ["net/tcp", "net/tcp6"] {
        if let Ok(text) = std::fs::read_to_string(root.join(file)) {
            all.extend(parse_net(&text));
        }
    }
    let picked =
        std::fs::read_to_string(root.join("sys/net/ipv4/ip_local_port_range")).ok().and_then(|t| parse_range(&t));
    all.retain(|_, port| picked.is_none_or(|(low, high)| !(low..=high).contains(port)));
    all
}

/// Every process, as `/proc` lists them now.
#[cfg(target_os = "linux")]
pub(crate) fn processes(root: &Path) -> Vec<Process> {
    let Ok(dir) = std::fs::read_dir(root) else { return Vec::new() };
    dir.filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.bytes().all(|b| b.is_ascii_digit())))
        // Gone between the listing and the read: nobody's port.
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("stat")).ok())
        .filter_map(|text| parse_stat(&text))
        .collect()
}

/// Reject unreadable credentials and processes that changed identity, even
/// if the daemon happens to have permission to read their descriptors.
pub(crate) fn same_user(status: &str, uid: u32) -> bool {
    let Some(ids) = status.lines().find_map(|line| line.strip_prefix("Uid:")) else { return false };
    let ids: Vec<_> = ids.split_whitespace().collect();
    ids.len() == 4 && ids.iter().all(|id| id.parse::<u32>() == Ok(uid))
}

/// Only plausible owners have their descriptors walked. In particular,
/// unrelated processes outside the session folders cost no fd scan.
#[cfg(target_os = "linux")]
pub(crate) fn attribute(root: &Path, sessions: &[SessionRoot], listening: &HashMap<u64, u16>, uid: u32) -> Found {
    let processes = processes(root);
    let owners = super::owners(&processes, &super::leaders(sessions));
    let mut found = Found::new();
    for process in processes {
        let Some((session, detached)) = owner(root, process.pid, &owners, sessions, uid) else { continue };
        for inode in sockets(root, process.pid) {
            if let Some(port) = listening.get(&inode) {
                found.entry(session).or_default().push(ListeningPort { port: *port, detached });
            }
        }
    }
    super::tidy(found, None)
}

/// Whose `pid` is: the session its ancestry or kernel session names
/// (`owners`), else the one its cwd falls in (D420) — `true` then. None for
/// a process of another user, or of nobody.
#[cfg(target_os = "linux")]
fn owner(
    root: &Path,
    pid: u32,
    owners: &HashMap<u32, SessionId>,
    sessions: &[SessionRoot],
    uid: u32,
) -> Option<(SessionId, bool)> {
    let dir = root.join(pid.to_string());
    let status = std::fs::read_to_string(dir.join("status")).ok()?;
    if !same_user(&status, uid) {
        return None;
    }
    owners.get(&pid).map(|id| (*id, false)).or_else(|| {
        let cwd = std::fs::read_link(dir.join("cwd")).ok()?;
        Some((super::cwd_owner(&cwd, sessions)?, true))
    })
}

/// The socket inodes among `pid`'s descriptors; none for a process gone.
#[cfg(target_os = "linux")]
fn sockets(root: &Path, pid: u32) -> Vec<u64> {
    let Ok(fds) = std::fs::read_dir(root.join(pid.to_string()).join("fd")) else { return Vec::new() };
    fds.filter_map(Result::ok)
        .filter_map(|fd| std::fs::read_link(fd.path()).ok())
        .filter_map(|link| link.to_str().and_then(socket_inode))
        .collect()
}

/// The listening sockets of `port`, by inode, as the scan counts them.
#[cfg(target_os = "linux")]
fn inodes_of(root: &Path, port: u16) -> HashSet<u64> {
    listening(root).into_iter().filter(|(_, at)| *at == port).map(|(inode, _)| inode).collect()
}

/// Who holds `port` for `session` now (D432), by the scan's own rule: the
/// session's processes with one of the port's sockets among their
/// descriptors; and of them and of the members of their process groups,
/// whose each is and what each is called.
#[cfg(target_os = "linux")]
pub(crate) fn holders(root: &Path, sessions: &[SessionRoot], session: SessionId, port: u16, uid: u32) -> Holders {
    let inodes = inodes_of(root, port);
    if inodes.is_empty() {
        return Holders::default();
    }
    let processes = processes(root);
    let owners = super::owners(&processes, &super::leaders(sessions));
    let mine = |pid: u32| owner(root, pid, &owners, sessions, uid).is_some_and(|(owner, _)| owner == session);
    let listeners: Vec<u32> = processes
        .iter()
        .map(|process| process.pid)
        .filter(|pid| mine(*pid) && sockets(root, *pid).iter().any(|inode| inodes.contains(inode)))
        .collect();
    let groups: HashSet<u32> =
        processes.iter().filter(|p| listeners.contains(&p.pid)).filter_map(|p| p.group).collect();
    let near: Vec<u32> = processes
        .iter()
        .filter(|p| listeners.contains(&p.pid) || p.group.is_some_and(|group| groups.contains(&group)))
        .map(|p| p.pid)
        .collect();
    let names = near
        .iter()
        .filter_map(|pid| {
            let name = std::fs::read_to_string(root.join(pid.to_string()).join("comm")).ok()?;
            Some((*pid, name.trim().to_string()))
        })
        .collect();
    let mine = near.iter().copied().filter(|pid| mine(*pid)).collect();
    Holders { processes, listeners, mine, names }
}

/// Which of `pids` still hold a listening socket of `port`.
#[cfg(target_os = "linux")]
pub(crate) fn still(root: &Path, port: u16, pids: &[u32]) -> Vec<u32> {
    let inodes = inodes_of(root, port);
    pids.iter().copied().filter(|pid| sockets(root, *pid).iter().any(|inode| inodes.contains(inode))).collect()
}
