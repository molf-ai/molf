//! The holder's command line, the same on every system: what the daemon's
//! `client::command` writes.

use std::{path::PathBuf, time::Duration};

pub(crate) struct Request {
    /// `runtime/h`, where the holder's socket — its marker on Windows — goes.
    pub(crate) dir: PathBuf,
    /// `--name`: what the socket, the marker and the pipe are called, drawn
    /// by the daemon (D311).
    pub(crate) name: String,
    pub(crate) id: u64,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    /// `--birth-ms`: the birth deadline, for tests that cannot wait a
    /// minute for it. No daemon passes it.
    pub(crate) birth: Option<Duration>,
    /// `--conpty`, Windows: the folder of molf's own `conpty.dll`; `None`
    /// is the system's ConPTY (`system`, or nothing said).
    #[cfg_attr(unix, allow(dead_code))]
    pub(crate) conpty: Option<PathBuf>,
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
}

pub(crate) const USAGE: &str =
    "usage: molf-hold DIR ID COLS ROWS --name NAME [--birth-ms MS] [--conpty DIR|system] -- PROGRAM [ARGS…]";

/// `DIR ID COLS ROWS --name NAME [--birth-ms MS] [--conpty DIR|system] --
/// PROGRAM [ARGS…]`.
pub(crate) fn parse(args: &[String]) -> Option<Request> {
    let split = args.iter().position(|arg| arg == "--")?;
    let (head, tail) = (&args[..split], &args[split + 1..]);
    let (program, rest) = tail.split_first()?;
    let mut fixed = Vec::new();
    let mut birth = None;
    let mut conpty = None;
    let mut name = None;
    let mut head = head.iter();
    while let Some(arg) = head.next() {
        match arg.as_str() {
            "--name" => name = Some(head.next()?.clone()).filter(|name| crate::is_name(name)),
            "--birth-ms" => birth = Some(Duration::from_millis(head.next()?.parse().ok()?)),
            "--conpty" => conpty = Some(head.next()?.clone()),
            _ => fixed.push(arg),
        }
    }
    let [dir, id, cols, rows] = fixed.as_slice() else { return None };
    Some(Request {
        dir: PathBuf::from(dir),
        name: name?,
        id: id.parse().ok()?,
        cols: cols.parse().ok()?,
        rows: rows.parse().ok()?,
        birth,
        conpty: conpty.filter(|dir| dir != "system").map(PathBuf::from),
        program: program.clone(),
        args: rest.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_string).collect()
    }

    #[test]
    fn a_daemons_command_line_reads_back() {
        let name = crate::new_name();
        let line = format!("/run/h 7 80 24 --name {name} --conpty system --birth-ms 300 -- sh -c true");
        let request = parse(&words(&line)).expect("parsed");
        assert_eq!((request.id, request.cols, request.rows), (7, 80, 24));
        assert_eq!(request.name, name);
        assert_eq!(request.birth, Some(Duration::from_millis(300)));
        assert_eq!(request.conpty, None);
        assert_eq!((request.program.as_str(), request.args.as_slice()), ("sh", &words("-c true")[..]));
    }

    /// A name that is not one a daemon draws would put a file anywhere.
    #[test]
    fn no_name_or_a_name_not_drawn_is_no_request() {
        assert!(parse(&words("/run/h 7 80 24 -- sh")).is_none());
        assert!(parse(&words("/run/h 7 80 24 --name ../x -- sh")).is_none());
    }
}
