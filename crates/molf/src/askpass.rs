//! molf as `ssh`'s `SSH_ASKPASS` (D201, D213): when another computer wants
//! a password, a key's passphrase or a yes for a host it has not seen, `ssh`
//! runs this executable with its question as the one argument, and takes
//! what it prints as the answer.
//!
//! The question is not asked here. It goes to the window that started
//! `ssh`, through a socket of that window's (`MOLF_ASKPASS` names it), and
//! the window asks it in a sheet of its own, where the person is already
//! looking (D213). A window of our own, as before, surfaced over everything
//! and came back every five seconds after a refusal.

use std::{
    io::{BufRead as _, BufReader, Write as _},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

/// The variable the window sets on the `ssh` it starts: its socket.
pub const VARIABLE: &str = "MOLF_ASKPASS";
/// The computer that `ssh` is reaching, as the window calls it.
pub const COMPUTER: &str = "MOLF_ASKPASS_COMPUTER";

/// Where a window process listens for questions. One per process: two
/// window processes may run at once for a moment (A4).
pub fn socket(runtime: &Path) -> PathBuf {
    runtime.join(format!("askpass-{}.sock", std::process::id()))
}

/// One line from `askpass` to the window.
#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub computer: String,
    pub question: String,
}

/// One line back: the answer, or `None` when the person said no.
#[derive(Debug, Serialize, Deserialize)]
pub struct Reply {
    pub answer: Option<String>,
}

/// Asks the window, prints the answer and returns 0; returns 1 when the
/// person said no, or there was no window to ask — `ssh` then gives up on
/// that way in.
pub fn run(question: String) -> i32 {
    let Some(socket) = std::env::var_os(VARIABLE) else { return 1 };
    let computer = std::env::var(COMPUTER).unwrap_or_default();
    match ask(Path::new(&socket), Request { computer, question }) {
        Ok(Some(answer)) => {
            println!("{answer}");
            0
        }
        Ok(None) => 1,
        Err(error) => {
            // Logged only when a developer asked for it (`MOLF_LOG`): this
            // stderr is `ssh`'s, and its last line is shown to the person
            // as what `ssh` said.
            tracing::warn!("no window to ask: {error}");
            1
        }
    }
}

fn ask(socket: &Path, request: Request) -> std::io::Result<Option<String>> {
    let mut stream = UnixStream::connect(socket)?;
    let mut line = serde_json::to_string(&request)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    let reply: Reply = serde_json::from_str(answer.trim())?;
    Ok(reply.answer)
}

/// What `ssh` asked, as the window shows it: the known questions in words
/// of ours, anything else as `ssh` put it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// A key's passphrase; the key's file name.
    Passphrase { key: String },
    /// An account's password; `user@host` as `ssh` named it.
    Password { account: String },
    /// A host never seen: its name and the key's fingerprint line.
    NewHost { host: String, fingerprint: String },
    /// Anything else — a PIN, a confirmation — shown as it came.
    Other { question: String, secret: bool },
}

impl Asked {
    pub fn parse(question: &str) -> Self {
        let text = question.trim();
        if let Some(rest) = text.strip_prefix("Enter passphrase for key '")
            && let Some(path) = rest.split('\'').next()
        {
            let key = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(path.into());
            return Asked::Passphrase { key };
        }
        if let Some(account) = text.strip_suffix("'s password:") {
            return Asked::Password { account: account.to_string() };
        }
        if let Some(rest) = text.strip_prefix("The authenticity of host '") {
            let named = rest.split('\'').next().unwrap_or_default();
            // `server (1.2.3.4)`, or `[server]:2222 ([127.0.0.1]:2222)`.
            let host = named.split(" (").next().unwrap_or(named).trim_start_matches('[');
            let host = host.split(']').next().unwrap_or(host).to_string();
            let fingerprint =
                text.lines().find(|l| l.contains("fingerprint is")).map(str::trim).unwrap_or_default().to_string();
            return Asked::NewHost { host, fingerprint };
        }
        let lower = text.to_lowercase();
        let secret = lower.contains("password") || lower.contains("passphrase") || lower.contains("pin");
        Asked::Other { question: text.to_string(), secret }
    }

    /// Typed, not shown as typed.
    pub fn secret(&self) -> bool {
        match self {
            Asked::Passphrase { .. } | Asked::Password { .. } => true,
            Asked::NewHost { .. } => false,
            Asked::Other { secret, .. } => *secret,
        }
    }

    /// Answered with a button, nothing typed: `yes`.
    pub fn trust(&self) -> bool {
        matches!(self, Asked::NewHost { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_known_questions_are_named() {
        assert_eq!(
            Asked::parse("Enter passphrase for key '/home/ada/.ssh/id_ed25519': "),
            Asked::Passphrase { key: "id_ed25519".into() }
        );
        assert_eq!(Asked::parse("ada@devbox's password: "), Asked::Password { account: "ada@devbox".into() });
        let new = "The authenticity of host 'server (192.168.1.40)' can't be established.\n\
                   ED25519 key fingerprint is SHA256:abc.\n\
                   This key is not known by any other names.\n\
                   Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(
            Asked::parse(new),
            Asked::NewHost { host: "server".into(), fingerprint: "ED25519 key fingerprint is SHA256:abc.".into() }
        );
        let ported = "The authenticity of host '[server]:2222 ([127.0.0.1]:2222)' can't be established.";
        assert!(matches!(Asked::parse(ported), Asked::NewHost { host, .. } if host == "server"));
    }

    #[test]
    fn anything_else_is_shown_as_it_came_and_a_secret_is_masked() {
        let pin = Asked::parse("Enter PIN for ECDSA-SK key /home/ada/.ssh/id_ecdsa_sk: ");
        assert!(pin.secret());
        assert!(matches!(pin, Asked::Other { .. }));
        assert!(!Asked::parse("Allow use of key id_ed25519?").secret());
    }

    /// The askpass end against a stand-in window: the question goes over,
    /// the answer comes back; a refusal is no answer.
    #[test]
    fn a_question_goes_to_the_window_and_the_answer_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ask.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let window = std::thread::spawn(move || {
            for answer in [Some("open-sesame".to_string()), None] {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let request: Request = serde_json::from_str(line.trim()).unwrap();
                assert_eq!(request.computer, "devbox");
                let mut reply = serde_json::to_string(&Reply { answer }).unwrap();
                reply.push('\n');
                (&stream).write_all(reply.as_bytes()).unwrap();
            }
        });
        let request = || Request { computer: "devbox".into(), question: "ada@devbox's password: ".into() };
        assert_eq!(ask(&path, request()).unwrap().as_deref(), Some("open-sesame"));
        assert_eq!(ask(&path, request()).unwrap(), None);
        window.join().unwrap();
    }
}
