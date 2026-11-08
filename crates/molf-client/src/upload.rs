//! A file sent to a daemon (D315): the window's and the phone's one way of
//! doing it. The daemon answers every piece, and a few unanswered pieces are
//! all that is ever on the wire — the screens of other sessions on the same
//! connection queue behind at most a megabyte, not behind the whole file.

use std::{collections::VecDeque, io::Read, path::PathBuf};

use molf_proto::{Call, CallError, CallResult};

use futures::channel::oneshot;

/// What one piece carries: what the daemon's tests send too.
pub const PIECE: usize = 256 * 1024;

/// Pieces sent and not yet answered. One would leave the link idle for a
/// round trip per piece — over `ssh` to another continent, most of the
/// time; more only queues other sessions' screens behind the file.
pub const IN_FLIGHT: usize = 4;

#[derive(Debug)]
pub enum Failed {
    /// The daemon refused, or the connection ended under the upload.
    Refused(CallError),
    /// The file could not be read here.
    Read(std::io::Error),
    /// The person stopped it.
    Cancelled,
}

/// Sends `size` bytes of `source` as `name` and answers the path the daemon
/// put them at, once all of them are there. `call` puts a call on the wire
/// to the daemon — `Client::request`, or the window's way, whose answers
/// come in order with its other news and whose stand-in daemon in the tests
/// has no client at all. `progress` hears the bytes the
/// daemon has taken; `cancelled` is asked before every piece. Whatever ends
/// it early — a refusal, a read that failed, a cancel, the future dropped —
/// tells the daemon, which deletes what came.
pub async fn send(
    call: impl Fn(Call) -> oneshot::Receiver<CallResult>,
    name: &str,
    size: u64,
    source: &mut dyn Read,
    mut progress: impl FnMut(u64),
    cancelled: impl Fn() -> bool,
) -> Result<PathBuf, Failed> {
    let (file, path) = match call(Call::FileBegin { name: name.to_string(), size }).await {
        Ok(CallResult::FileBegun { file, path }) => (file, path.0),
        other => return Err(Failed::Refused(refusal(other))),
    };
    let mut upload = Begun { call: &call, file: Some(file) };
    let mut unanswered = VecDeque::new();
    let (mut sent, mut taken) = (0u64, 0u64);
    while sent < size || !unanswered.is_empty() {
        if cancelled() {
            return Err(Failed::Cancelled);
        }
        if sent < size && unanswered.len() < IN_FLIGHT {
            let mut data = vec![0; PIECE.min((size - sent) as usize)];
            source.read_exact(&mut data).map_err(Failed::Read)?;
            let length = data.len() as u64;
            unanswered.push_back((length, call(Call::FileChunk { file, offset: sent, data })));
            sent += length;
            continue;
        }
        let Some((length, answer)) = unanswered.pop_front() else { break };
        match answer.await {
            Ok(CallResult::Ok) => {
                taken += length;
                progress(taken);
            }
            other => return Err(Failed::Refused(refusal(other))),
        }
    }
    match call(Call::FileEnd { file }).await {
        Ok(CallResult::Ok) => {
            upload.file = None;
            Ok(path)
        }
        other => Err(Failed::Refused(refusal(other))),
    }
}

fn refusal(answer: Result<CallResult, oneshot::Canceled>) -> CallError {
    match answer {
        Ok(CallResult::Error(error)) => error,
        Ok(other) => CallError::failed(format!("unexpected answer: {other:?}")),
        Err(_) => CallError::failed("connection closed"),
    }
}

/// An upload the daemon knows of and that has not ended well: dropped, it
/// asks the daemon to delete what came. A refused one is gone there already,
/// and the cancel is refused in turn — harmless, and simpler than telling
/// the two apart.
struct Begun<'a, F: Fn(Call) -> oneshot::Receiver<CallResult>> {
    call: &'a F,
    file: Option<u64>,
}

impl<F: Fn(Call) -> oneshot::Receiver<CallResult>> Drop for Begun<'_, F> {
    fn drop(&mut self) {
        if let Some(file) = self.file {
            // Nobody waits for the answer: dropping the receiver leaves
            // the call on the wire (`Client::request`).
            drop((self.call)(Call::FileCancel { file }));
        }
    }
}

/// A path as the program in a terminal reads it: bare when nothing in it
/// means anything to a shell, otherwise quoted the way the shells of its
/// machine read quotes — what a terminal's own drop does. Which machine is
/// read off the path: one with a drive (`C:\\`) is Windows'.
pub fn quoted(path: &str) -> String {
    let windows = path.as_bytes().get(1..3) == Some(&b":\\"[..]);
    let plain = |c: char| c.is_alphanumeric() || "/._-+,:@%=".contains(c) || (windows && c == '\\');
    if !path.is_empty() && path.chars().all(plain) {
        return path.to_string();
    }
    if windows {
        return format!("\"{path}\"");
    }
    format!("'{}'", path.replace('\'', r"'\''"))
}

/// The paths of a batch as one paste, with a space after it for whatever
/// is typed next.
pub fn paste_text(paths: &[String]) -> String {
    let mut text = paths.join(" ");
    text.push(' ');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_quoted_only_when_a_shell_would_split_it() {
        assert_eq!(quoted("/home/me/shot.png"), "/home/me/shot.png");
        assert_eq!(quoted("/home/me/my shot.png"), "'/home/me/my shot.png'");
        assert_eq!(quoted("/tmp/it's.png"), r"'/tmp/it'\''s.png'");
        assert_eq!(quoted("/tmp/$HOME.png"), "'/tmp/$HOME.png'");
        assert_eq!(quoted("~/shot.png"), "'~/shot.png'", "no tilde to expand");
        assert_eq!(quoted(r"C:\Users\me\shot.png"), r"C:\Users\me\shot.png");
        assert_eq!(quoted(r"C:\Users\Some One\shot.png"), r#""C:\Users\Some One\shot.png""#);
    }
}
