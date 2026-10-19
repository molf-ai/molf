//! Listening ports on macOS (D330): the processes from `ps`, their
//! listening sockets from `lsof`, restricted to the daemon's user.
//! macOS has no `/proc`, and what `libproc` says of a socket is a union
//! of kernel structures `libc` does not carry; two programs every Mac has
//! are the smaller risk. Only a window's own Mac runs this — the servers the
//! owner forwards run on Linux.
//!
//! The functions that run those programs are compiled on every Unix, not
//! only on macOS, so that the Linux build — the one the tests run on —
//! type-checks them too; only macOS calls them.

#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]

use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    process::{Command, Stdio},
};

use molf_proto::{ListeningPort, SessionId};

use super::{Found, Process, SessionRoot, stop::Holders};

/// What macOS picks a port from for a socket bound to port 0
/// (`net.inet.ip.portrange.first`/`last`, IANA's dynamic range).
const PICKED: (u16, u16) = (49152, 65535);

/// What `ps` is asked for: the program's path last, since it may hold
/// spaces.
const PS_COLUMNS: &str = "pid=,ppid=,pgid=,uid=,ruid=,comm=";

/// A process as `ps` says it: with its program's name, and whether it is
/// our user's — effective and real user both.
pub(crate) struct Ps {
    pub process: Process,
    pub name: String,
    pub ours: bool,
}

/// `ps -A -o PS_COLUMNS`: every process, each with its group and its
/// program's name. No session: macOS's `ps` names a session by its kernel
/// address, not by its leader. Another user's are kept, marked: a group
/// with one of them in it is not ours to signal whole (D432), as `sudo`
/// in a job is not.
pub(crate) fn parse_ps(text: &str, uid: u32) -> Vec<Ps> {
    /// The number at the start of `rest`, `rest` moved past it.
    fn number(rest: &mut &str) -> Option<u32> {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        *rest = after.trim_start();
        word.parse().ok()
    }
    text.lines()
        .filter_map(|line| {
            let mut rest = line.trim_start();
            let (pid, ppid, group) = (number(&mut rest)?, number(&mut rest)?, number(&mut rest)?);
            let (user, real) = (number(&mut rest)?, number(&mut rest)?);
            let name = rest.trim_end().rsplit('/').next().unwrap_or_default().to_string();
            let process = Process { pid, ppid, session: None, group: Some(group) };
            Some(Ps { process, name, ours: user == uid && real == uid })
        })
        .collect()
}

/// What a program printed, or nothing when it could not be run. `lsof`
/// that finds nothing exits with 1 and prints nothing.
fn output(command: &mut Command) -> Option<Vec<u8>> {
    command.stdin(Stdio::null()).stderr(Stdio::null()).output().ok().map(|o| o.stdout)
}

/// Every process, each with its program's name and whether it is `uid`'s.
#[cfg(unix)]
fn processes(uid: u32) -> Vec<Ps> {
    output(Command::new("/bin/ps").args(["-A", "-o", PS_COLUMNS]))
        .map(|ps| parse_ps(&String::from_utf8_lossy(&ps), uid))
        .unwrap_or_default()
}

/// The folders `pids` of `uid` are in: one `lsof` for all of them, none
/// for no pid.
#[cfg(unix)]
fn cwds(pids: &[u32], uid: u32) -> HashMap<u32, std::path::PathBuf> {
    if pids.is_empty() {
        return HashMap::new();
    }
    let pids: Vec<_> = pids.iter().map(u32::to_string).collect();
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
#[cfg(unix)]
pub(crate) fn look(sessions: &[SessionRoot]) -> Found {
    let uid = super::uid();
    let processes: Vec<Process> = processes(uid).into_iter().filter(|ps| ps.ours).map(|ps| ps.process).collect();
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
    let cwds = cwds(&detached, uid);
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

/// The processes of `uid` with a listening socket of `port` that a
/// connection to `localhost` reaches, as `lsof` says; `-p` narrows it to
/// `pids` when there are some.
#[cfg(unix)]
fn listening_on(port: u16, uid: u32, pids: Option<&[u32]>) -> Option<Vec<u32>> {
    let mut lsof = Command::new("/usr/sbin/lsof");
    lsof.args(["-nP", "-a", "-u", &uid.to_string(), &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-F", "pn"]);
    if let Some(pids) = pids {
        lsof.arg("-p").arg(pids.iter().map(u32::to_string).collect::<Vec<_>>().join(","));
    }
    let text = output(&mut lsof)?;
    let mut found: Vec<u32> = parse_lsof(&String::from_utf8_lossy(&text))
        .into_iter()
        .filter(|(_, at)| *at == port)
        .map(|(pid, _)| pid)
        .collect();
    found.sort_unstable();
    found.dedup();
    Some(found)
}

/// Who holds `port` for `session` now (D432), by the scan's own rule:
/// the port's listeners that are the session's by ancestry, else by cwd;
/// and of them and of the members of their process groups, whose each is
/// and what each is called. The cwd of those no session's tree holds comes
/// from one more `lsof`, as in [`look`]. A port of the kernel's picked
/// range is nobody's, as the scan has it: no chip stands for it.
#[cfg(unix)]
pub(crate) fn holders(sessions: &[SessionRoot], session: SessionId, port: u16, uid: u32) -> Holders {
    if (PICKED.0..=PICKED.1).contains(&port) {
        return Holders::default();
    }
    let Some(candidates) = listening_on(port, uid, None).filter(|found| !found.is_empty()) else {
        return Holders::default();
    };
    let named = processes(uid);
    // Another user's processes stay in what `plan` sees, as `/proc` keeps
    // them on Linux: a group with one in it is signalled member by member.
    let processes: Vec<Process> = named.iter().map(|ps| ps.process).collect();
    let ours: HashSet<u32> = named.iter().filter(|ps| ps.ours).map(|ps| ps.process.pid).collect();
    // Owners as the scan finds them: by our user's processes only.
    let our_processes: Vec<Process> = processes.iter().filter(|p| ours.contains(&p.pid)).copied().collect();
    let owners = super::owners(&our_processes, &super::leaders(sessions));
    let groups: HashSet<u32> =
        processes.iter().filter(|p| candidates.contains(&p.pid)).filter_map(|p| p.group).collect();
    let mut near: Vec<u32> = processes
        .iter()
        .filter(|p| p.group.is_some_and(|group| groups.contains(&group)))
        .map(|p| p.pid)
        .chain(candidates.iter().copied())
        .collect();
    near.sort_unstable();
    near.dedup();
    let unowned: Vec<u32> =
        near.iter().copied().filter(|pid| ours.contains(pid) && !owners.contains_key(pid)).collect();
    let cwds = cwds(&unowned, uid);
    let mine = |pid: &u32| {
        ours.contains(pid)
            && match owners.get(pid) {
                Some(owner) => *owner == session,
                None => cwds.get(pid).and_then(|cwd| super::cwd_owner(cwd, sessions)) == Some(session),
            }
    };
    let listeners = candidates.into_iter().filter(|pid| mine(pid)).collect();
    let names = named.into_iter().filter(|ps| near.contains(&ps.process.pid)).map(|ps| (ps.process.pid, ps.name));
    Holders {
        listeners,
        mine: near.iter().copied().filter(|pid| mine(pid)).collect(),
        names: names.collect(),
        processes,
    }
}

/// Which of `pids` still hold a listening socket of `port`; `None` when
/// `lsof` cannot say — not all of them, which would have SIGKILL sent on a
/// guess.
#[cfg(unix)]
pub(crate) fn still(port: u16, pids: &[u32], uid: u32) -> Option<Vec<u32>> {
    if pids.is_empty() {
        return Some(Vec::new());
    }
    listening_on(port, uid, Some(pids))
}
