//! Listening ports from `/proc` (D330). The reading of text is pure and
//! tested everywhere; the reading of files is Linux's.

#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use std::{
    collections::HashMap,
    net::{Ipv4Addr, Ipv6Addr},
};

use molf_proto::SessionId;

use super::{Found, Process};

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

/// `/proc/<pid>/stat`: its id, its parent's and its session. The name in
/// parentheses may hold spaces and parentheses of its own; what follows the
/// last `)` is plain.
pub(crate) fn parse_stat(text: &str) -> Option<Process> {
    let (head, rest) = text.rsplit_once(')')?;
    let pid = head.split_once('(')?.0.trim().parse().ok()?;
    // state, ppid, pgrp, session
    let fields: Vec<&str> = rest.split_whitespace().take(4).collect();
    let ppid = fields.get(1)?.parse().ok()?;
    let session = fields.get(3)?.parse().ok();
    Some(Process { pid, ppid, session })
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
pub(crate) fn listening() -> HashMap<u64, u16> {
    let mut all = HashMap::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        if let Ok(text) = std::fs::read_to_string(file) {
            all.extend(parse_net(&text));
        }
    }
    all
}

/// Every process, as `/proc` lists them now.
#[cfg(target_os = "linux")]
pub(crate) fn processes() -> Vec<Process> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.bytes().all(|b| b.is_ascii_digit())))
        // Gone between the listing and the read: nobody's port.
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("stat")).ok())
        .filter_map(|text| parse_stat(&text))
        .collect()
}

/// The ports each session's processes hold among their descriptors.
#[cfg(target_os = "linux")]
pub(crate) fn attribute(owners: &HashMap<u32, SessionId>, listening: &HashMap<u64, u16>) -> Found {
    let mut found: HashMap<SessionId, Vec<u16>> = HashMap::new();
    for (pid, session) in owners {
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        for fd in fds.filter_map(Result::ok) {
            let Ok(link) = std::fs::read_link(fd.path()) else { continue };
            if let Some(port) = link.to_str().and_then(socket_inode).and_then(|inode| listening.get(&inode)) {
                found.entry(*session).or_default().push(*port);
            }
        }
    }
    let picked = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").ok().and_then(|t| parse_range(&t));
    super::tidy(found, picked)
}
