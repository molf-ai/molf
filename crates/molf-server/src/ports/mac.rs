//! Listening ports on macOS (D330): the processes from `ps`, their
//! listening sockets from `lsof`, restricted to the daemon's user.
//! macOS has no `/proc`, and what `libproc` says of a socket is a union
//! of kernel structures `libc` does not carry; two programs every Mac has
//! are the smaller risk. Only a window's own Mac runs this — the servers the
//! owner forwards run on Linux.

#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]

use std::{collections::HashMap, net::IpAddr};

use molf_proto::ListeningPort;

use super::{Found, Process, SessionRoot};

/// What macOS picks a port from for a socket bound to port 0
/// (`net.inet.ip.portrange.first`/`last`, IANA's dynamic range).
const PICKED: (u16, u16) = (49152, 65535);

/// `ps -A -o pid=,ppid=,uid=,ruid=`: only our user. No session: macOS's
/// `ps` names a session by its kernel address, not by its leader.
pub(crate) fn parse_ps(text: &str, uid: u32) -> Vec<Process> {
    text.lines()
        .filter_map(|line| {
            let mut numbers = line.split_whitespace().map(str::parse::<u32>);
            let (Some(Ok(pid)), Some(Ok(ppid))) = (numbers.next(), numbers.next()) else { return None };
            if numbers.next()? != Ok(uid) || numbers.next()? != Ok(uid) {
                return None;
            }
            Some(Process { pid, ppid, session: None })
        })
        .collect()
}

/// Cwd fields share the pid/name framing with socket fields, but names
/// remain paths, including spaces and colons.
pub(crate) fn parse_cwds(text: &str) -> HashMap<u32, std::path::PathBuf> {
    let mut pid = None;
    let mut found = HashMap::new();
    for line in text.lines() {
        if let Some(number) = line.strip_prefix('p') {
            pid = number.parse().ok();
        } else if let (Some(path), Some(pid)) = (line.strip_prefix('n'), pid) {
            let path = std::path::PathBuf::from(path);
            if path.is_absolute() {
                found.insert(pid, path);
            }
        }
    }
    found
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
pub(crate) fn look(sessions: &[SessionRoot]) -> Found {
    use std::process::{Command, Stdio};
    let output =
        |command: &mut Command| command.stdin(Stdio::null()).stderr(Stdio::null()).output().ok().map(|o| o.stdout);
    let Some(ps) = output(Command::new("/bin/ps").args(["-A", "-o", "pid=,ppid=,uid=,ruid="])) else {
        return Found::new();
    };
    let uid = super::uid();
    let processes = parse_ps(&String::from_utf8_lossy(&ps), uid);
    let owners = super::owners(&processes, &super::leaders(sessions));
    if processes.is_empty() {
        return Found::new();
    }
    let pids: Vec<String> = processes.iter().map(|p| p.pid.to_string()).collect();
    // `-a`: the conditions together — these processes' listening TCP
    // sockets. Nothing found is exit 1 and no output.
    let Some(lsof) = output(
        Command::new("/usr/sbin/lsof")
            .args(["-nP", "-a", "-u", &uid.to_string(), "-iTCP", "-sTCP:LISTEN", "-F", "pn", "-p"])
            .arg(pids.join(",")),
    ) else {
        return Found::new();
    };
    let listening: Vec<_> = parse_lsof(&String::from_utf8_lossy(&lsof))
        .into_iter()
        .filter(|(_, port)| !(PICKED.0..=PICKED.1).contains(port))
        .collect();
    let mut detached: Vec<_> = listening.iter().map(|(pid, _)| *pid).filter(|pid| !owners.contains_key(pid)).collect();
    detached.sort_unstable();
    detached.dedup();
    // One extra lsof for unowned listeners, not a subprocess per pid or
    // per process on the host. No listener means no cwd query.
    let cwds = if detached.is_empty() {
        HashMap::new()
    } else {
        let pids: Vec<_> = detached.iter().map(u32::to_string).collect();
        output(Command::new("/usr/sbin/lsof").args([
            "-a",
            "-u",
            &uid.to_string(),
            "-p",
            &pids.join(","),
            "-d",
            "cwd",
            "-Fn",
        ]))
        .map(|bytes| parse_cwds(&String::from_utf8_lossy(&bytes)))
        .unwrap_or_default()
    };
    let mut found = Found::new();
    for (pid, port) in listening {
        let owner = owners
            .get(&pid)
            .map(|id| (*id, false))
            .or_else(|| Some((super::cwd_owner(cwds.get(&pid)?, sessions)?, true)));
        if let Some((session, detached)) = owner {
            found.entry(session).or_default().push(ListeningPort { port, detached });
        }
    }
    super::tidy(found, Some(PICKED))
}
