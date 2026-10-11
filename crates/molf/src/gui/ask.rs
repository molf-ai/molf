//! `ssh`'s questions, asked in the window (D213). `askpass` — this
//! executable, run by `ssh` — connects to the window's socket with the
//! question and waits; the window shows it as a sheet under its top bar and
//! writes the answer back. One question at a time, in the order they came.

use std::{
    io::{BufRead as _, BufReader, Write as _},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
};

use futures::{StreamExt as _, channel::mpsc::unbounded};
use gpui_kit::Context;

use super::shell::Shell;
use crate::askpass::{Asked, Reply, Request};

/// A question waiting for the person.
pub struct Pending {
    pub id: u64,
    /// The computer as the window calls it.
    pub computer: String,
    pub asked: Asked,
    stream: UnixStream,
}

impl Pending {
    /// A question as a test asks it, and the askpass end of its line.
    #[cfg(test)]
    pub fn for_tests(id: u64, computer: &str, question: &str) -> (Self, UnixStream) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        (Pending { id, computer: computer.into(), asked: Asked::parse(question), stream: ours }, theirs)
    }

    /// The answer, or `None` for no; either way the question is done.
    pub fn answer(mut self, answer: Option<String>) {
        let mut line = serde_json::to_string(&Reply { answer }).unwrap_or_default();
        line.push('\n');
        // An askpass that went away — ssh gave up meanwhile — needs nothing.
        let _ = self.stream.write_all(line.as_bytes());
    }
}

/// The socket, its listening thread, and the questions into the shell. The
/// socket goes when the window process does.
pub struct Listening {
    path: PathBuf,
}

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// How long `askpass` may take to say its question once connected.
const READ_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The sockets of window processes that are gone: a crash leaves its file
/// behind, one per run. Nobody answering on it is what makes it stale — a
/// window that runs answers, whatever its pid.
fn remove_stale(runtime: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(runtime) else { return };
    for entry in entries.map_while(Result::ok) {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !(name.starts_with("askpass-") && name.ends_with(".sock")) {
            continue;
        }
        let path = entry.path();
        if let Err(error) = UnixStream::connect(&path)
            && error.kind() == std::io::ErrorKind::ConnectionRefused
        {
            tracing::debug!("a gone window's {name} removed");
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub fn listen(dirs: &molf_platform::Dirs, cx: &mut Context<Shell>) -> Option<Listening> {
    // Before any daemon made it: the window may start first (D207).
    if let Err(error) = dirs.ensure_runtime() {
        tracing::warn!("ssh questions cannot be asked here: {error}");
        return None;
    }
    let path = crate::askpass::socket(&dirs.runtime);
    let _ = std::fs::remove_file(&path);
    remove_stale(&dirs.runtime);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(error) => {
            tracing::warn!("ssh questions cannot be asked here: {error}");
            return None;
        }
    };
    let (sender, mut questions) = unbounded::<(Request, UnixStream)>();
    std::thread::Builder::new()
        .name("askpass".into())
        .spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                // Each on a thread of its own, and only so long: whoever
                // connects and says nothing must not hold up the next
                // question.
                let to_shell = sender.clone();
                let _ = std::thread::Builder::new().name("askpass-read".into()).spawn(move || {
                    let _ = stream.set_read_timeout(Some(READ_WAIT));
                    let mut line = String::new();
                    if BufReader::new(&stream).read_line(&mut line).is_err() {
                        return;
                    }
                    let Ok(request) = serde_json::from_str::<Request>(line.trim()) else { return };
                    tracing::debug!(computer = %request.computer, "ssh asks");
                    let _ = to_shell.unbounded_send((request, stream));
                });
                if sender.is_closed() {
                    break;
                }
            }
        })
        .ok()?;
    cx.spawn(async move |this, cx| {
        let mut next = 1;
        while let Some((request, stream)) = questions.next().await {
            let pending =
                Pending { id: next, computer: request.computer, asked: Asked::parse(&request.question), stream };
            next += 1;
            if this.update(cx, |shell, cx| shell.on_ask(pending, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
    Some(Listening { path })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A socket nobody listens on is a gone window's and goes; one that is
    /// listened on stays.
    #[test]
    fn a_gone_windows_socket_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let alive = dir.path().join("askpass-1.sock");
        let _listening = UnixListener::bind(&alive).unwrap();
        let gone = dir.path().join("askpass-2.sock");
        drop(UnixListener::bind(&gone).unwrap());
        let other = dir.path().join("daemon.sock");
        drop(UnixListener::bind(&other).unwrap());
        remove_stale(dir.path());
        assert!(alive.exists());
        assert!(!gone.exists());
        assert!(other.exists(), "not ours to touch");
    }
}
