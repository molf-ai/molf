//! Listening ports on macOS (D330): the processes from `ps`, their
//! listening sockets from `lsof`, asked about the sessions' processes only.
//! macOS has no `/proc`, and what `libproc` says of a socket is a union
//! of kernel structures `libc` does not carry; two programs every Mac has
//! are the smaller risk. Only a window's own Mac runs this — the servers the
//! owner forwards run on Linux.

#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]

use std::{collections::HashMap, net::IpAddr};

use molf_proto::SessionId;

use super::{Found, Process};

/// What macOS picks a port from for a socket bound to port 0
/// (`net.inet.ip.portrange.first`/`last`, IANA's dynamic range).
const PICKED: (u16, u16) = (49152, 65535);

/// `ps -A -o pid=,ppid=`: every process and its parent. No session: macOS's
/// `ps` names a session by its kernel address, not by its leader.
pub(crate) fn parse_ps(text: &str) -> Vec<Process> {
    text.lines()
        .filter_map(|line| {
            let mut numbers = line.split_whitespace().map(str::parse::<u32>);
            let (Some(Ok(pid)), Some(Ok(ppid))) = (numbers.next(), numbers.next()) else { return None };
            Some(Process { pid, ppid, session: None })
        })
        .collect()
}

/// `lsof -F pn` of listening TCP sockets: each process's `p<pid>`, then a
/// `n<address>:<port>` per socket. Only those reached through loopback.
pub(crate) fn parse_lsof(text: &str) -> Vec<(u32, u16)> {
    let mut pid = None;
    let mut found = Vec::new();
    for line in text.lines() {
        if let Some(number) = line.strip_prefix('p') {
            pid = number.parse().ok();
        } else if let (Some(name), Some(pid)) = (line.strip_prefix('n'), pid) {
            let Some((host, port)) = name.rsplit_once(':') else { continue };
            let Ok(port) = port.parse::<u16>() else { continue };
            let host = host.trim_start_matches('[').trim_end_matches(']');
            let reachable = host == "*"
                || host == "localhost"
                || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified());
            if reachable {
                found.push((pid, port));
            }
        }
    }
    found
}

/// One look: the processes, whose of them are the sessions', and their
/// listening sockets.
#[cfg(target_os = "macos")]
pub(crate) fn look(leaders: &[(SessionId, u32)]) -> Found {
    use std::process::{Command, Stdio};
    let output =
        |command: &mut Command| command.stdin(Stdio::null()).stderr(Stdio::null()).output().ok().map(|o| o.stdout);
    let Some(ps) = output(Command::new("/bin/ps").args(["-A", "-o", "pid=,ppid="])) else { return Found::new() };
    let owners = super::owners(&parse_ps(&String::from_utf8_lossy(&ps)), leaders);
    if owners.is_empty() {
        return Found::new();
    }
    let pids: Vec<String> = owners.keys().map(u32::to_string).collect();
    // `-a`: the conditions together — these processes' listening TCP
    // sockets. Nothing found is exit 1 and no output.
    let Some(lsof) = output(
        Command::new("/usr/sbin/lsof")
            .args(["-nP", "-a", "-iTCP", "-sTCP:LISTEN", "-F", "pn", "-p"])
            .arg(pids.join(",")),
    ) else {
        return Found::new();
    };
    let mut found: HashMap<SessionId, Vec<u16>> = HashMap::new();
    for (pid, port) in parse_lsof(&String::from_utf8_lossy(&lsof)) {
        if let Some(session) = owners.get(&pid) {
            found.entry(*session).or_default().push(port);
        }
    }
    super::tidy(found, Some(PICKED))
}
