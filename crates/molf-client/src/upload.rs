//! A file sent to a daemon (D315): the window's and the phone's one way of
//! doing it — and a recording on its way to the speech service, which goes
//! the same way (D359). The daemon answers every piece. How many pieces are
//! on the wire unanswered is the connection's to decide (`pace`): here they
//! are only cut, handed over, and counted as they are answered.

use std::{collections::VecDeque, io::Read, path::PathBuf};

use molf_proto::{Call, CallError, CallResult};

use futures::channel::oneshot;

pub use molf_proto::pace::PIECE;

/// Pieces handed to the connection and not yet answered, in bytes: what an
/// upload holds in memory. As much as the connection ever lets fly, so it
/// is never the reason a link stands idle.
pub const AHEAD: usize = molf_proto::pace::MOST;

/// How much more the daemon has to have taken before `progress` hears of
/// it again. Pieces are small for the link's sake; a bar redrawn — on the
/// phone, a list handed to the interface — for each would be hundreds a
/// second on a fast one.
const PROGRESS_STEP: u64 = 256 * 1024;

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
/// has no client at all. `progress` hears the bytes the daemon has taken;
/// `cancelled` is asked before every piece. Whatever ends
/// it early — a refusal, a read that failed, a cancel, the future dropped —
/// tells the daemon, which deletes what came.
pub async fn send(
    call: impl Fn(Call) -> oneshot::Receiver<CallResult>,
    name: &str,
    size: u64,
    source: &mut dyn Read,
    progress: impl FnMut(u64),
    cancelled: impl Fn() -> bool,
) -> Result<PathBuf, Failed> {
    let (file, path) = match call(Call::FileBegin { name: name.to_string(), size }).await {
        Ok(CallResult::FileBegun { file, path }) => (file, path.0),
        other => return Err(Failed::Refused(refusal(other))),
    };
    let mut upload = Begun { call: &call, file: Some(file) };
    pieces(&call, file, size, source, progress, cancelled).await?;
    match call(Call::FileEnd { file }).await {
        Ok(CallResult::Ok) => {
            upload.file = None;
            Ok(path)
        }
        other => Err(Failed::Refused(refusal(other))),
    }
}

/// Sends a recording — a WAV — and answers the number the daemon knows it
/// by: what `Call::Transcribe` names. In pieces like a file, and for the
/// same reason: a minute of speech is megabytes, and as one message nothing
/// else would get through until all of it had. The call for the text is
/// the caller's, made the way it makes its other calls; a recording that
/// did not get there is cancelled here — and so is one `cancelled` says
/// nobody waits for any more. A caller that takes the number and then makes
/// no `Transcribe` owes the daemon a `FileCancel`: until one of the two, the
/// daemon holds the recording.
pub async fn recording(
    call: impl Fn(Call) -> oneshot::Receiver<CallResult>,
    wav: &[u8],
    cancelled: impl Fn() -> bool,
) -> Result<u64, CallError> {
    let size = wav.len() as u64;
    let audio = match call(Call::AudioBegin { size }).await {
        Ok(CallResult::AudioBegun { audio }) => audio,
        other => return Err(refusal(other)),
    };
    let mut upload = Begun { call: &call, file: Some(audio) };
    match pieces(&call, audio, size, &mut &wav[..], |_| {}, cancelled).await {
        Ok(()) => {
            upload.file = None;
            Ok(audio)
        }
        Err(Failed::Refused(error)) => Err(error),
        Err(failed) => Err(CallError::failed(format!("recording not sent: {failed:?}"))),
    }
}

/// The bytes of upload `file`, piece by piece, until the daemon has
/// answered every one.
async fn pieces(
    call: &impl Fn(Call) -> oneshot::Receiver<CallResult>,
    file: u64,
    size: u64,
    source: &mut dyn Read,
    mut progress: impl FnMut(u64),
    cancelled: impl Fn() -> bool,
) -> Result<(), Failed> {
    let mut unanswered = VecDeque::new();
    let (mut sent, mut taken, mut told) = (0u64, 0u64, 0u64);
    while sent < size || !unanswered.is_empty() {
        if cancelled() {
            return Err(Failed::Cancelled);
        }
        if sent < size && ((sent - taken) as usize) < AHEAD {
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
                if taken - told >= PROGRESS_STEP || taken == size {
                    told = taken;
                    progress(taken);
                }
            }
            other => return Err(Failed::Refused(refusal(other))),
        }
    }
    Ok(())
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
