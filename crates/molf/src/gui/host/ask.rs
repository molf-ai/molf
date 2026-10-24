//! `ssh`'s questions, asked in the window (D213). `askpass` — this
//! executable, run by `ssh` — connects to the window's socket with the
//! question and waits; the window shows it as a sheet under its top bar and
//! writes the answer back. One question at a time, in the order they came.

use std::{
    io::{BufRead as _, BufReader, Write as _},
    path::PathBuf,
};

use molf_platform::socket::UnixStream;

use futures::{StreamExt as _, channel::mpsc::unbounded};
use gpui_kit::Context;

use molf_core::link::window::Event;

use crate::{
    askpass::{Asked, Reply, Request},
    gui::{shell::Shell, table::HostId},
};

/// A question waiting for the person.
pub struct Pending {
    pub id: u64,
    /// The host as the window calls it.
    pub host: String,
    pub asked: Asked,
    stream: UnixStream,
}

impl Pending {
    /// A question as a test asks it, and the askpass end of its line.
    #[cfg(test)]
    pub fn for_tests(id: u64, host: &str, question: &str) -> (Self, UnixStream) {
        let (ours, theirs) = molf_platform::socket::pair().unwrap();
        (Pending { id, host: host.into(), asked: Asked::parse(question), stream: ours }, theirs)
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
    // Whoever connects is answered what the person types — a password, too:
    // only this user, as the daemon's socket (`bind_private`).
    let listener = match molf_platform::socket::bind_private(&path) {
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
                    tracing::debug!(host = %request.host, "ssh asks");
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
            let pending = Pending { id: next, host: request.host, asked: Asked::parse(&request.question), stream };
            next += 1;
            if this.update(cx, |shell, cx| shell.on_ask(pending, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
    Some(Listening { path })
}

impl Shell {
    /// `ssh` asks (D213): shown in the window in front, after any question
    /// before it — or, when its host's link is not trying (taken out,
    /// its try already over, an `ssh` killed by the next one asking late),
    /// answered no at once: nobody waits for that answer.
    pub(in crate::gui) fn on_ask(&mut self, pending: Pending, cx: &mut Context<Self>) {
        let Some(host) = self.host_named(&pending.host).filter(|c| self.links.contains_key(c)) else {
            tracing::debug!(host = %pending.host, "ssh asks of a host no longer here");
            return pending.answer(None);
        };
        // The link says what becomes of it: `Ask` shows it, `Decline`
        // answers it no.
        self.asked = Some(pending);
        self.drive(host, Event::Question, cx);
        // Neither: a link that is leaving takes no event and says nothing,
        // and a question kept here would leave `askpass` waiting for good.
        self.decline_question();
        cx.notify();
    }

    /// The question just asked, shown after any before it.
    pub(in crate::gui) fn show_question(&mut self, host: HostId) {
        if let Some(pending) = self.asked.take() {
            self.asks.push_back((host, pending));
        }
    }

    /// The question just asked belongs to a try that is over.
    pub(in crate::gui) fn decline_question(&mut self) {
        if let Some(pending) = self.asked.take() {
            tracing::debug!(host = %pending.host, "ssh asks for a try that is over");
            pending.answer(None);
        }
    }

    /// The question the window shows now.
    pub fn ask(&self) -> Option<&Pending> {
        self.asks.front().map(|(_, pending)| pending)
    }

    /// The person answered question `id`; `None` is no.
    pub fn answer_ask(&mut self, id: u64, answer: Option<String>, cx: &mut Context<Self>) {
        let Some(at) = self.asks.iter().position(|(_, p)| p.id == id) else { return };
        let Some((host, pending)) = self.asks.remove(at) else { return };
        let no = answer.is_none();
        pending.answer(answer);
        self.drive(host, Event::Answered { no }, cx);
        cx.notify();
    }

    /// The try at `host` is over, or the host is: its questions
    /// are answered no.
    pub(in crate::gui) fn close_questions(&mut self, host: HostId) {
        let (gone, kept): (std::collections::VecDeque<_>, std::collections::VecDeque<_>) =
            std::mem::take(&mut self.asks).into_iter().partition(|(c, _)| *c == host);
        self.asks = kept;
        for (_, pending) in gone {
            pending.answer(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use molf_platform::socket::UnixListener;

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
        // A test beside this one spawns children, and until a child execs it
        // holds a copy of every descriptor — the dropped listener included,
        // so a connect is queued instead of refused. A crashed window, the
        // case this is for, leaves no such copy; here it is waited out
        // (as in `molf_platform::running`).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        remove_stale(dir.path());
        while gone.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
            remove_stale(dir.path());
        }
        assert!(alive.exists());
        assert!(!gone.exists());
        assert!(other.exists(), "not ours to touch");
    }
}
