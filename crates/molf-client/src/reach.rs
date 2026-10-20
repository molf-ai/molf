//! How a client gets to a daemon's socket: this machine's ([`Local`]), or
//! another host's through the system's `ssh` ([`Ssh`], D201).
//!
//! Everything here blocks, so a window calls it from threads of its own.
//! What ties it to one client is handed in, never reached for: its build,
//! the protocol the daemon must speak, the file a daemon is started from, the program `ssh`
//! asks its questions through, and where the progress of a copy goes. The
//! words for what went wrong are the client's too: this module returns
//! [`Fault`] and [`ProxyStatus`], the window words them.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use molf_platform::{Dirs, socket::UnixStream};
use molf_proto::ProxyStatus;
use parking_lot::Mutex;

use crate::daemon::{self, NoDaemon, Wait};

/// This machine's daemon, of one protocol (D286).
pub struct Local {
    dirs: Dirs,
    wire: String,
}

impl Local {
    /// `wire` is the protocol's fingerprint, [`molf_proto::WIRE`] outside
    /// tests.
    pub fn new(dirs: Dirs, wire: impl Into<String>) -> Self {
        Self { dirs, wire: wire.into() }
    }

    /// A socket to the daemon, starting one from the file `server` names
    /// when none runs. Never gives up on a daemon that is starting: a
    /// machine under load takes what it takes (DM1, D66). With `replace`, a
    /// daemon of another protocol is stopped for this one (D204).
    pub fn reach(&self, server: impl Fn() -> io::Result<PathBuf>, replace: bool) -> Result<UnixStream, NoDaemon> {
        let mut spawn = || daemon::spawn(&server()?, &self.dirs);
        daemon::ensure(&self.dirs, &self.wire, Some(&mut spawn), replace, &Wait::default())
    }
}

/// Why `ssh` brought nothing back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// What `ssh` said last on its way out.
    Said(String),
    /// `ssh` itself could not be run.
    NoSsh(String),
    /// Nothing came back within the wait, and `ssh` said nothing.
    NoAnswer,
    /// The link closed before molf there said a word, or the host was
    /// let go of, and `ssh` said nothing.
    Closed,
    /// This side could not set up the link: the socket pair.
    Socket(String),
    /// The file to copy could not be read.
    Copy(String),
}

/// Why a try at another host ended without a socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreached {
    /// No word from molf there.
    Fault(Fault),
    /// molf there answered, and not `ready`: another build, no server of
    /// ours, a daemon that could not start, or a status this build does not
    /// know.
    Answered(ProxyStatus),
}

/// The program `ssh` runs to ask a question (`SSH_ASKPASS`, D213), and what
/// it needs to find whoever asks it.
#[derive(Debug, Clone)]
pub struct Askpass {
    pub program: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

/// How long the first link may take: an `ssh` handshake, a jump host, a
/// `molf-server` that starts its daemon in a login shell.
const STATUS_WAIT: Duration = Duration::from_secs(60);
/// How often the waits look whether a question is open, or a process ended.
const STATUS_SLICE: Duration = Duration::from_millis(250);
/// How long a copy of the server may go without a byte moving before it is
/// given up: the link is dead, and the progress must not show for ever.
const INSTALL_STALL: Duration = Duration::from_secs(60);

/// Another host's daemon (D201): the system's `ssh` to it, with its
/// configuration, keys, `ProxyJump` and `known_hosts` as in a terminal, and
/// `molf-server proxy` there joining the stream to the daemon's socket. The
/// stream is one end of a socket pair whose other end is `ssh`'s stdin and
/// stdout, so the connection is a unix socket like this machine's.
///
/// Shared by whoever holds the host and the threads that try it; only
/// [`Ssh::let_go`] ends what it runs — a thread that finishes ends nothing
/// but its own process.
pub struct Ssh {
    /// What `ssh` knows the host by.
    name: String,
    /// Where `ssh` keeps the master connection all links to one host share.
    control: PathBuf,
    askpass: Option<Askpass>,
    children: Mutex<Children>,
    /// A question of this host's is open: the waits below are paused.
    asking: AtomicBool,
    /// `ssh` itself; another program in the tests.
    program: PathBuf,
    /// How long a copy may go without a byte moving (`put_file`).
    stall: Duration,
}

/// The `ssh` processes of a host: one trying or holding the link, one
/// copying the server. Each is killed and waited for when it is done with
/// or replaced, so none is left a zombie.
#[derive(Default)]
struct Children {
    connect: Option<Child>,
    install: Option<Child>,
    /// The host was let go of: a process started after that is ended
    /// at once.
    gone: bool,
}

#[derive(Clone, Copy)]
enum Slot {
    Connect,
    Install,
}

impl Children {
    fn slot(&mut self, slot: Slot) -> &mut Option<Child> {
        match slot {
            Slot::Connect => &mut self.connect,
            Slot::Install => &mut self.install,
        }
    }
}

fn end(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// The socket of the master connection to `destination`, under `runtime`:
/// the window's links, and `molf --import-orca`, which goes through the
/// window's master when there is one (D394). Not `ssh`'s own `%C`: its 40 hex characters, and the 17 `ssh` appends
/// while it binds, take a path under macOS's `/var/folders/…/T/molf-$UID`
/// past the 104 bytes a socket path may have there ("unix_listener: path
/// … too long for Unix domain socket"). 64 bits of FNV-1a over the
/// destination tell one person's hosts apart as well, and leave the path
/// under 80 bytes on macOS.
pub fn control_path(runtime: &Path, destination: &str) -> PathBuf {
    let hash = destination
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    runtime.join(format!("ssh-{hash:016x}"))
}

impl Ssh {
    /// `ssh` to `name`, its master connection kept under `runtime`.
    pub fn new(name: String, runtime: &Path, askpass: Option<Askpass>) -> Self {
        Self::with_program(name, runtime, askpass, PathBuf::from("ssh"), INSTALL_STALL)
    }

    fn with_program(name: String, runtime: &Path, askpass: Option<Askpass>, program: PathBuf, stall: Duration) -> Self {
        Self {
            control: control_path(runtime, &name),
            name,
            askpass,
            children: Mutex::default(),
            asking: AtomicBool::new(false),
            program,
            stall,
        }
    }

    /// A question of this host's `ssh` is open, or no longer: the wait
    /// for the first link and a copy's stall do not count while a person
    /// types (D213).
    pub fn asking(&self, open: bool) {
        self.asking.store(open, Ordering::Release);
    }

    /// The host is let go of: its link and its copy end here and now,
    /// and whatever a thread starts after this is ended at once.
    pub fn let_go(&self) {
        let (connect, install) = {
            let mut children = self.children.lock();
            children.gone = true;
            (children.connect.take(), children.install.take())
        };
        connect.into_iter().chain(install).for_each(end);
    }

    /// `ssh` to this host with its options: one master connection per
    /// host, questions asked through `askpass` (D201, D213).
    ///
    /// Not on Windows: Win32-OpenSSH has no connection sharing
    /// (PowerShell/Win32-OpenSSH#405, open since 2016), so every link there
    /// is a handshake of its own and may ask its question again
    /// (plan/windows.md, slice 9).
    fn ssh(&self) -> Command {
        let mut ssh = Command::new(&self.program);
        ssh.arg("-T");
        if cfg!(unix) {
            ssh.args(["-o", "ControlMaster=auto"])
                .arg("-o")
                .arg(format!("ControlPath={}", self.control.display()))
                .args(["-o", "ControlPersist=60"]);
        }
        // A link that died is found out within a minute, not at the next
        // keystroke.
        ssh.args(["-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"]);
        if let Some(askpass) = &self.askpass {
            ssh.env("SSH_ASKPASS", &askpass.program)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .envs(askpass.env.iter().cloned());
        }
        molf_platform::process::no_console(&mut ssh);
        ssh
    }

    /// `child` becomes the one in `slot`, ending the one before; a host
    /// already let go of ends it at once instead. Its pid, while kept.
    fn keep(&self, slot: Slot, child: Child) -> Option<u32> {
        let mut children = self.children.lock();
        if children.gone {
            drop(children);
            end(child);
            return None;
        }
        let id = child.id();
        if let Some(old) = children.slot(slot).replace(child) {
            end(old);
        }
        Some(id)
    }

    /// The process in `slot` is done with, if it is still `id`.
    fn release(&self, slot: Slot, id: u32) {
        let mut children = self.children.lock();
        let taken = match children.slot(slot) {
            kept @ Some(_) if kept.as_ref().is_some_and(|c| c.id() == id) => kept.take(),
            _ => None,
        };
        drop(children);
        if let Some(child) = taken {
            end(child);
        }
    }

    /// Whether `id` in `slot` has exited, reaping it if so; `None` when it
    /// is no longer there — replaced, or ended by the host let go of.
    fn exited(&self, slot: Slot, id: u32) -> Option<Option<ExitStatus>> {
        let mut children = self.children.lock();
        let kept = children.slot(slot);
        let child = kept.as_mut().filter(|c| c.id() == id)?;
        match child.try_wait() {
            Ok(Some(status)) => {
                kept.take();
                Some(Some(status))
            }
            Ok(None) => Some(None),
            // Not ours to wait for any more: as good as gone, and not a
            // success.
            Err(_) => {
                kept.take();
                Some(Some(molf_platform::process::failure()))
            }
        }
    }

    /// The `ssh` holding a link that came up is reaped when it ends — the
    /// link closed, the network went — rather than staying a zombie until
    /// the next attempt.
    fn reap_when_done(self: &Arc<Self>, id: u32) {
        let this = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("ssh-reaper".into()).spawn(move || {
            loop {
                std::thread::sleep(STATUS_SLICE * 4);
                let Some(ssh) = this.upgrade() else { return };
                if !matches!(ssh.exited(Slot::Connect, id), Some(None)) {
                    return;
                }
            }
        });
    }

    /// Copies `local` to `path` over there (D212): into a file beside it,
    /// made executable, then moved in place, so a copy cut short never
    /// passes for the server. `progress` hears the bytes sent of all, from
    /// a thread of the copy's. A copy that stalls (not counting a question
    /// being answered) is given up, and one whose host is let go of
    /// ends with it.
    pub fn put_file(
        &self,
        local: &Path,
        path: &str,
        progress: impl Fn(u64, u64) + Send + 'static,
    ) -> Result<(), Fault> {
        use std::io::{Read as _, Write as _};
        let mut file = std::fs::File::open(local).map_err(|e| Fault::Copy(format!("{}: {e}", local.display())))?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let quoted = format!("'{}'", path.replace('\'', r"'\''"));
        let script = format!(
            "mkdir -p \"$(dirname {quoted})\" && cat > {quoted}.part && chmod 755 {quoted}.part && mv {quoted}.part {quoted}"
        );
        let mut ssh = self.ssh();
        ssh.arg("--")
            .arg(&self.name)
            .arg(format!("sh -c '{}'", script.replace('\'', r"'\''")))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = ssh.spawn().map_err(|e| Fault::NoSsh(e.to_string()))?;
        drop(ssh);
        let mut stdin = child.stdin.take().ok_or(Fault::Closed)?;
        let (said, reader) = self.listen(&mut child);
        let Some(id) = self.keep(Slot::Install, child) else { return Err(Fault::Closed) };
        // The bytes go from a thread of their own: a stalled `ssh` blocks
        // the write, and only a kill of it unblocks the write with an error.
        let sent = Arc::new(AtomicU64::new(0));
        let writer = {
            let sent = sent.clone();
            std::thread::spawn(move || -> io::Result<()> {
                let mut buffer = vec![0u8; 256 * 1024];
                loop {
                    let read = file.read(&mut buffer)?;
                    if read == 0 {
                        return Ok(());
                    }
                    stdin.write_all(&buffer[..read])?;
                    let now = sent.fetch_add(read as u64, Ordering::AcqRel) + read as u64;
                    progress(now, size);
                }
            })
        };
        let (mut seen, mut idle) = (0, Duration::ZERO);
        let status = loop {
            match self.exited(Slot::Install, id) {
                Some(Some(status)) => break Some(status),
                // Ended by the host let go of.
                None => break None,
                Some(None) => {}
            }
            std::thread::sleep(STATUS_SLICE);
            let now = sent.load(Ordering::Acquire);
            if now != seen {
                (seen, idle) = (now, Duration::ZERO);
            } else if !self.asking.load(Ordering::Acquire) {
                idle += STATUS_SLICE;
            }
            if idle >= self.stall {
                tracing::warn!(host = %self.name, "the copy of molf-server stalled at {now} of {size} bytes");
                self.release(Slot::Install, id);
                let _ = writer.join();
                return Err(Fault::NoAnswer);
            }
        };
        let written = writer.join().unwrap_or_else(|_| Err(io::Error::other("the copy panicked")));
        if let Some(reader) = reader {
            let _ = reader.join();
        }
        let Some(status) = status else { return Err(Fault::Closed) };
        if status.success() && written.is_ok() && sent.load(Ordering::Acquire) == size {
            return Ok(());
        }
        if let Err(error) = written {
            tracing::debug!(host = %self.name, "the copy of molf-server broke off: {error}");
        }
        let said = said.lock().clone();
        Err(if said.is_empty() { Fault::Closed } else { Fault::Said(said) })
    }

    /// What `ssh` says goes to the log as it comes; the last of it is the
    /// reason when nothing else is.
    fn listen(&self, child: &mut Child) -> (Arc<Mutex<String>>, Option<std::thread::JoinHandle<()>>) {
        let said = Arc::new(Mutex::new(String::new()));
        let reader = child.stderr.take().map(|stderr| {
            let (said, name) = (said.clone(), self.name.clone());
            std::thread::spawn(move || {
                use std::io::BufRead as _;
                for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
                    tracing::info!(host = %name, "ssh: {line}");
                    *said.lock() = line;
                }
            })
        });
        (said, reader)
    }

    /// `local` on this machine's loopback to `remote` on the host's, over
    /// the master connection the link already keeps (D331): no handshake,
    /// no question, nothing to end later but the forward itself. Fails
    /// when the master is gone — the link is down — or the port here is
    /// taken.
    pub fn forward(&self, local: u16, remote: u16) -> Result<(), Fault> {
        self.ask_master(Forward::Open, local, remote)
    }

    /// The forward [`forward`](Self::forward) made, ended.
    pub fn cancel_forward(&self, local: u16, remote: u16) -> Result<(), Fault> {
        self.ask_master(Forward::Cancel, local, remote)
    }

    fn ask_master(&self, what: Forward, local: u16, remote: u16) -> Result<(), Fault> {
        if cfg!(windows) {
            return Err(Fault::NoSsh("no connection sharing on Windows".into()));
        }
        let mut ssh = forward_command(&self.program, &self.control, &self.name, what, local, remote);
        molf_platform::process::no_console(&mut ssh);
        let output = ssh
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| Fault::NoSsh(e.to_string()))?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or_default();
        tracing::info!(host = %self.name, local, remote, "ssh -O: {said}");
        Err(if said.is_empty() { Fault::Closed } else { Fault::Said(said.to_string()) })
    }

    /// A socket to the daemon of `build` there, or why not. With `replace`,
    /// a daemon of another build there is stopped for one of `build`
    /// (D204).
    pub fn connect(self: &Arc<Self>, build: &str, replace: bool) -> Result<UnixStream, Unreached> {
        let failed = |error: io::Error| Unreached::Fault(Fault::Socket(error.to_string()));
        let (ours, theirs) = molf_platform::socket::pair().map_err(failed)?;
        let mut ssh = self.ssh();
        ssh.arg("--").arg(&self.name).arg(remote_command(build, replace));
        ssh.stderr(Stdio::piped());
        // The command goes with the start: its copies of the other end,
        // kept, would hide `ssh` going away, and a refused sign-in would wait
        // out the status link's minute instead of being heard at once.
        let mut child = molf_platform::socket::spawn_joined(ssh, theirs)
            .map_err(|e| Unreached::Fault(Fault::NoSsh(e.to_string())))?;
        let (said, reader) = self.listen(&mut child);
        // Kept before the wait, so that the host let go of meanwhile
        // ends it — and with it the wait.
        let Some(id) = self.keep(Slot::Connect, child) else { return Err(Unreached::Fault(Fault::Closed)) };
        let mut stream = ours;
        let status = match status_line(&self.name, &mut stream, STATUS_WAIT, &self.asking) {
            Ok(status) => status,
            Err(error) => {
                let timed_out = matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut);
                // Done with either way: ended and waited for, so its last
                // words are through the pipe before they are taken.
                self.release(Slot::Connect, id);
                if let Some(reader) = reader {
                    let _ = reader.join();
                }
                let said = said.lock().clone();
                tracing::debug!(host = %self.name, "no status line: {error}");
                return Err(Unreached::Fault(match () {
                    _ if !said.is_empty() => Fault::Said(said),
                    _ if timed_out => Fault::NoAnswer,
                    _ => Fault::Closed,
                }));
            }
        };
        if status == ProxyStatus::Ready {
            self.reap_when_done(id);
            return Ok(stream);
        }
        // Nothing more is wanted of this `ssh`.
        self.release(Slot::Connect, id);
        Err(Unreached::Answered(status))
    }
}

/// What `ssh -O` asks of a master connection about a port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Forward {
    Open,
    Cancel,
}

/// `ssh -O forward` (or `cancel`) `-L <local>:localhost:<remote>` to the
/// master behind `control` (D331). `localhost` on the far side, resolved
/// there as the server there resolved it when it bound "localhost": `sshd`
/// tries each address the name has, so Vite on `::1` is reached where
/// `localhost` names `::1` too. A server bound to `::1` by hand on a host
/// whose `localhost` is `127.0.0.1` alone (Debian's `/etc/hosts`) is not.
/// No bind address here: `ssh` binds loopback, both families, and nothing
/// else.
fn forward_command(program: &Path, control: &Path, name: &str, what: Forward, local: u16, remote: u16) -> Command {
    let mut ssh = Command::new(program);
    ssh.arg("-o")
        .arg(format!("ControlPath={}", control.display()))
        .arg("-O")
        .arg(match what {
            Forward::Open => "forward",
            Forward::Cancel => "cancel",
        })
        .arg("-L")
        .arg(format!("{local}:localhost:{remote}"))
        .arg("--")
        .arg(name);
    ssh
}

/// What runs over there, through whatever shell the account has: the
/// server of `build`, handed over to its proxy, from the first place that
/// has one (D202, D228) — the copy a window puts there, a Linux archive's
/// `~/.local/bin`, a Mac's `molf.app`, then `PATH`, where nix and packages
/// put it. Failing that, the first one of this protocol (D286): a window
/// of last week's build reaches a host updated since. One of another
/// protocol is passed over: the window would not understand it (D99).
/// None — a `missing` status line saying
/// where the copy goes, and on what. Plain `sh` (`dash` will do) whatever
/// the login shell is, and no single quote inside, so fish and csh pass it
/// through untouched.
///
/// The known places are tried by name, `PATH` last: `ssh host cmd` reads no
/// profile, so Homebrew's, `~/.local/bin` and an app bundle are not on it.
fn remote_command(build: &str, replace: bool) -> String {
    let proxy = if replace { "proxy --replace" } else { "proxy" };
    let wire = molf_proto::WIRE;
    // The `missing` line is the one `ProxyStatus` the shell writes: a test
    // below reads it with that type.
    let script = format!(
        r#"b="{build}"; w="{wire}"; c="$HOME/.molf/server/$b/molf-server"; for t in "version $b" "wire $w"; do for f in "$c" "$HOME/.local/bin/molf-server" "/Applications/flof.app/Contents/MacOS/molf-server" "$HOME/Applications/flof.app/Contents/MacOS/molf-server" "/Applications/molf.app/Contents/MacOS/molf-server" "$HOME/Applications/molf.app/Contents/MacOS/molf-server" "$(command -v molf-server 2>/dev/null)"; do if [ -n "$f" ] && [ -x "$f" ] && [ "$("$f" ${{t% *}} 2>/dev/null)" = "${{t#* }}" ]; then exec "$f" {proxy}; fi; done; done; printf '{{"status":"missing","platform":"%s","path":"%s"}}\n' "$(uname -sm)" "$c""#
    );
    // The script's own quotes are single ones only in printf's format,
    // which the outer single quotes cannot hold: they are closed and
    // reopened around a quoted one, the usual `'\''`.
    format!("sh -c '{}'", script.replace('\'', r"'\''"))
}

/// The proxy's first line, a byte at a time: whatever follows it is the
/// protocol and must stay in the socket (D204). `wait` is counted only
/// while nobody is answering a question of `ssh`'s (`asking`): a person
/// typing a passphrase is not a host out of reach.
fn status_line(host: &str, stream: &mut UnixStream, wait: Duration, asking: &AtomicBool) -> io::Result<ProxyStatus> {
    use std::io::Read as _;
    let slice = STATUS_SLICE.min(wait);
    stream.set_read_timeout(Some(slice))?;
    let mut waited = Duration::ZERO;
    let mut line = Vec::new();
    let mut byte = [0u8];
    loop {
        // One byte: a timed-out read takes nothing from the stream.
        match stream.read_exact(&mut byte) {
            Ok(()) => {}
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if !asking.load(Ordering::Acquire) {
                    waited += slice;
                }
                if waited >= wait {
                    return Err(error);
                }
                continue;
            }
            Err(error) => return Err(error),
        }
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > 4096 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "no status line"));
        }
    }
    stream.set_read_timeout(None)?;
    let status = ProxyStatus::parse(&line).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if status == ProxyStatus::Unknown {
        // The line itself: `Unknown` keeps neither the status's name nor
        // what in it could not be read.
        tracing::warn!(host, "the proxy said what this build cannot read: {}", String::from_utf8_lossy(&line));
    }
    Ok(status)
}

/// What `uname -sm` says here: a server of this machine runs on a host
/// that says the same (D212). Nothing on Windows: no far host is Windows
/// (plan/windows.md), and a `uname` of Git's found on `PATH` would only
/// flash a console up.
pub fn platform_here() -> Option<String> {
    if cfg!(windows) {
        return None;
    }
    let out = Command::new("uname").arg("-sm").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    /// The command survives `sh -c` as one word and prints a status line
    /// that `ProxyStatus` reads when the server is not there.
    #[test]
    fn the_remote_command_says_where_the_server_was_looked_for() {
        let home = tempfile::tempdir().unwrap();
        let out = Command::new("sh")
            .arg("-c")
            .arg(remote_command("abc123", false))
            .env("HOME", home.path())
            // A molf-server on the machine's own PATH (a deployed host)
            // must not answer for the one under HOME.
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        let line = String::from_utf8(out.stdout).unwrap();
        let Ok(ProxyStatus::Missing { platform, path }) = ProxyStatus::parse(line.trim().as_bytes()) else {
            panic!("not a missing status: {line}")
        };
        assert!(path.ends_with(".molf/server/abc123/molf-server"));
        assert!(path.starts_with(&*home.path().to_string_lossy()));
        assert!(!platform.is_empty());
    }

    #[cfg(unix)]
    /// A `molf-server` of `build` at `path`, of another protocol: says its
    /// build, and what it was run as otherwise.
    fn server_at(path: &Path, build: &str) {
        server_of(path, build, "0000000000000000");
    }

    #[cfg(unix)]
    /// A `molf-server` of `build` and protocol `wire` at `path`.
    fn server_of(path: &Path, build: &str, wire: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = version ]; then echo {build}; elif [ \"$1\" = wire ]; then echo {wire}; else echo \"ran $0 $*\"; fi\n"
        );
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    /// What the far side prints for `remote_command`, with `home` as its
    /// `HOME` and `bin` first on a `PATH` that has nothing else of molf's.
    fn far_side(home: &Path, bin: &Path) -> String {
        let path = format!("{}:/usr/bin:/bin:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        // The test's own PATH may hold a real molf-server: it goes after a
        // shadow that is of no build.
        let out = Command::new("sh")
            .arg("-c")
            .arg(remote_command("abc123", false))
            .env("HOME", home)
            .env("PATH", path)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    }

    #[cfg(unix)]
    /// Each place is found, in its order; another build is passed over;
    /// none is `missing` with the copy's place.
    #[test]
    fn the_server_is_looked_for_where_molf_is_installed() {
        let home = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let (h, b) = (home.path(), bin.path());
        // A shadow of no build first on PATH, so that a real one further on
        // is never what the test finds.
        server_at(&b.join("molf-server"), "zzz");
        assert!(far_side(h, b).contains("\"status\":\"missing\""));
        assert!(far_side(h, b).contains(".molf/server/abc123/molf-server"));

        server_at(&b.join("molf-server"), "abc123");
        assert_eq!(far_side(h, b).trim(), format!("ran {}/molf-server proxy", b.display()), "from PATH");

        let app = h.join("Applications/molf.app/Contents/MacOS/molf-server");
        server_at(&app, "abc123");
        assert_eq!(far_side(h, b).trim(), format!("ran {} proxy", app.display()), "an app before PATH");

        let local = h.join(".local/bin/molf-server");
        server_at(&local, "other");
        assert_eq!(far_side(h, b).trim(), format!("ran {} proxy", app.display()), "another build passed over");
        server_at(&local, "abc123");
        assert_eq!(far_side(h, b).trim(), format!("ran {} proxy", local.display()), "~/.local/bin before an app");

        let copy = h.join(".molf/server/abc123/molf-server");
        server_at(&copy, "abc123");
        assert_eq!(far_side(h, b).trim(), format!("ran {} proxy", copy.display()), "the window's copy first");
    }

    #[cfg(unix)]
    /// No server of this build: one of this protocol does (D286), and one
    /// of this build still goes before it, wherever it is.
    #[test]
    fn a_server_of_this_protocol_stands_in_for_this_build() {
        let home = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let (h, b) = (home.path(), bin.path());
        server_at(&b.join("molf-server"), "zzz");
        let local = h.join(".local/bin/molf-server");
        server_of(&local, "newer", molf_proto::WIRE);
        assert_eq!(far_side(h, b).trim(), format!("ran {} proxy", local.display()), "same protocol");

        server_at(&b.join("molf-server"), "abc123");
        assert_eq!(far_side(h, b).trim(), format!("ran {}/molf-server proxy", b.display()), "this build first");
    }

    /// A stand-in for `ssh`: a script that ignores its arguments. Written
    /// by a child, not by the test: a neighbour test forking while this
    /// process held the file open for writing would carry the descriptor
    /// into its child, and the exec here would fail with `ETXTBSY` ("Text
    /// file busy") — a child's descriptor dies with the child.
    #[cfg(unix)]
    fn fake_ssh(dir: &Path, body: Body) -> PathBuf {
        let body = body.unix;
        let path = dir.join("ssh");
        let written = Command::new("/bin/sh")
            .args(["-c", r#"printf '%s\n' '#!/bin/sh' "$1" > "$2" && chmod 755 "$2""#, "sh", body])
            .arg(&path)
            .status()
            .unwrap();
        assert!(written.success());
        path
    }

    /// On Windows a `.cmd` of `cmd.exe`'s own words and nothing it starts:
    /// a program `cmd` starts inherits every inheritable handle it has,
    /// molf's pipes among them, whatever its own redirections say, and
    /// keeps them open after `cmd` is ended (measured on the stand: a
    /// `ping` held a stalled copy for its 30 s). The real `ssh.exe` starts
    /// nothing, and ending it ends the link.
    #[cfg(windows)]
    fn fake_ssh(dir: &Path, body: Body) -> PathBuf {
        let path = dir.join("ssh.cmd");
        std::fs::write(&path, format!("@echo off\r\n{}\r\n", body.windows)).unwrap();
        path
    }

    /// What the stand-in does, in the shell of each system.
    #[derive(Clone, Copy)]
    struct Body {
        #[cfg_attr(windows, allow(dead_code))]
        unix: &'static str,
        #[cfg_attr(unix, allow(dead_code))]
        windows: &'static str,
    }

    /// Takes no input and never answers until it is ended; on Windows a
    /// loop of `cmd` itself, which has no sleep of its own.
    const SILENT: Body = Body { unix: "exec sleep 30", windows: ":wait\r\ngoto wait" };

    fn remote(dir: &Path, body: Body, stall: Duration) -> Arc<Ssh> {
        Arc::new(Ssh::with_program("devbox".into(), &dir.join("r"), None, fake_ssh(dir, body), stall))
    }

    /// D331: a forward asks the master the link keeps, by its socket, for
    /// `localhost` on the far side — and cancels the same spelling.
    #[test]
    fn a_port_is_forwarded_over_the_master_the_link_keeps() {
        let control = Path::new("/run/molf/ssh-0123456789abcdef");
        let args = |what| {
            let command = forward_command(Path::new("ssh"), control, "opolelink", what, 3001, 3000);
            command.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        assert_eq!(
            args(Forward::Open),
            [
                "-o",
                "ControlPath=/run/molf/ssh-0123456789abcdef",
                "-O",
                "forward",
                "-L",
                "3001:localhost:3000",
                "--",
                "opolelink"
            ]
        );
        assert_eq!(args(Forward::Cancel)[3], "cancel");
        assert_eq!(args(Forward::Cancel)[5], "3001:localhost:3000", "the same forward, ended");
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_forward_says_what_ssh_said() {
        let dir = tempfile::tempdir().unwrap();
        let refused = Body {
            unix: "echo 'mux_client_forward: forwarding request failed: Port forwarding failed' >&2; exit 255",
            windows: "",
        };
        let ssh = remote(dir.path(), refused, INSTALL_STALL);
        assert_eq!(
            ssh.forward(3000, 3000),
            Err(Fault::Said("mux_client_forward: forwarding request failed: Port forwarding failed".into()))
        );
        let ok = tempfile::tempdir().unwrap();
        let ssh = remote(ok.path(), Body { unix: "exit 0", windows: "" }, INSTALL_STALL);
        assert_eq!(ssh.forward(3000, 3000), Ok(()));
        assert_eq!(ssh.cancel_forward(3000, 3000), Ok(()));
        assert!(nothing_kept(&ssh), "a forward keeps no process: the master holds it");
    }

    /// The master's socket fits a socket path under macOS's runtime
    /// directory, with the 17 bytes `ssh` appends while it binds, and is
    /// one per destination.
    #[test]
    fn the_control_path_fits_a_socket_on_macos() {
        let runtime = Path::new("/var/folders/f4/17v3xfmj75ggvfq1c0ln5h0r0000gn/T/molf-501");
        let path = control_path(runtime, "devbox");
        assert!(path.as_os_str().len() + 17 < 104, "{} is too long", path.display());
        assert_eq!(path, control_path(runtime, "devbox"));
        assert_ne!(path, control_path(runtime, "devbox2"));
    }

    fn nothing_kept(ssh: &Ssh) -> bool {
        let children = ssh.children.lock();
        children.connect.is_none() && children.install.is_none()
    }

    /// A copy that stops moving is given up, and its `ssh` is ended and
    /// waited for: the progress does not show for ever.
    #[test]
    fn a_stalled_copy_is_given_up() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = remote(dir.path(), SILENT, Duration::from_millis(500));
        let big = dir.path().join("molf-server");
        std::fs::write(&big, vec![0u8; 4 << 20]).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(ssh.put_file(&big, "/x/molf-server", |_, _| {}), Err(Fault::NoAnswer));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(nothing_kept(&ssh));
    }

    /// A copy that goes through reports its progress up to the whole file.
    #[test]
    fn a_copy_reports_its_progress() {
        let dir = tempfile::tempdir().unwrap();
        let swallow = Body {
            unix: "exec cat > /dev/null",
            windows: "powershell -NoProfile -Command \"[Console]::OpenStandardInput().CopyTo([IO.Stream]::Null)\" >nul",
        };
        let ssh = remote(dir.path(), swallow, INSTALL_STALL);
        let file = dir.path().join("molf-server");
        std::fs::write(&file, vec![0u8; 600 * 1024]).unwrap();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let into = heard.clone();
        assert_eq!(ssh.put_file(&file, "/x/molf-server", move |sent, size| into.lock().push((sent, size))), Ok(()));
        let heard = heard.lock();
        assert_eq!(heard.last(), Some(&(600 * 1024, 600 * 1024)));
        assert!(heard.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(nothing_kept(&ssh));
    }

    /// A host let go of ends its copy and its attempt at once, not when
    /// they would have given up by themselves.
    #[test]
    fn what_a_host_runs_ends_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = remote(dir.path(), SILENT, Duration::from_secs(60));
        let big = dir.path().join("molf-server");
        std::fs::write(&big, vec![0u8; 4 << 20]).unwrap();
        let copying = ssh.clone();
        let copy = std::thread::spawn(move || copying.put_file(&big, "/x/molf-server", |_, _| {}));
        let trying = ssh.clone();
        let attempt = std::thread::spawn(move || trying.connect("abc123", false).err());
        std::thread::sleep(Duration::from_millis(500));
        let started = std::time::Instant::now();
        ssh.let_go();
        assert_eq!(copy.join().unwrap(), Err(Fault::Closed));
        assert_eq!(attempt.join().unwrap(), Some(Unreached::Fault(Fault::Closed)));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(nothing_kept(&ssh));
    }

    /// An `ssh` that fails is waited for — no zombie until the next try —
    /// and its own last words are the reason.
    #[test]
    fn a_failed_attempt_leaves_no_process_and_keeps_ssh_words() {
        let dir = tempfile::tempdir().unwrap();
        let refused = Body {
            unix: "echo 'ssh: connect to host devbox port 22: Connection refused' >&2; exit 255",
            windows: "(echo ssh: connect to host devbox port 22: Connection refused)1>&2\r\nexit /b 255",
        };
        let ssh = remote(dir.path(), refused, INSTALL_STALL);
        assert_eq!(
            ssh.connect("abc123", false).err(),
            Some(Unreached::Fault(Fault::Said("ssh: connect to host devbox port 22: Connection refused".into())))
        );
        assert!(nothing_kept(&ssh));
        let quiet = tempfile::tempdir().unwrap();
        let ssh = remote(quiet.path(), Body { unix: "exit 255", windows: "exit /b 255" }, INSTALL_STALL);
        assert_eq!(ssh.connect("abc123", false).err(), Some(Unreached::Fault(Fault::Closed)));
    }

    /// molf there could not start its daemon: the answer is that, with
    /// where its log is there — not "no answer" (RM5).
    #[test]
    fn a_daemon_that_could_not_start_there_names_its_log() {
        let dir = tempfile::tempdir().unwrap();
        let failed = Body {
            unix: r#"echo '{"status":"failed","log":"/home/u/.local/state/molf/daemon.log"}'"#,
            windows: r#"echo {"status":"failed","log":"/home/u/.local/state/molf/daemon.log"}"#,
        };
        let ssh = remote(dir.path(), failed, INSTALL_STALL);
        assert_eq!(
            ssh.connect("abc123", false).err(),
            Some(Unreached::Answered(ProxyStatus::Failed { log: Some("/home/u/.local/state/molf/daemon.log".into()) }))
        );
        assert!(nothing_kept(&ssh));
        let quiet = tempfile::tempdir().unwrap();
        let ssh = remote(
            quiet.path(),
            Body { unix: r#"echo '{"status":"failed"}'"#, windows: r#"echo {"status":"failed"}"# },
            INSTALL_STALL,
        );
        assert_eq!(ssh.connect("abc123", false).err(), Some(Unreached::Answered(ProxyStatus::Failed { log: None })));
    }

    /// A status line of a known status with a field this build cannot
    /// read is still molf answering: `Unknown` (the window's "unexpected"),
    /// not the link closing.
    #[test]
    fn a_status_line_with_an_unreadable_field_is_an_answer() {
        let dir = tempfile::tempdir().unwrap();
        let mismatch = Body {
            unix: r#"echo '{"status":"build_mismatch","daemon":null}'"#,
            windows: r#"echo {"status":"build_mismatch","daemon":null}"#,
        };
        let ssh = remote(dir.path(), mismatch, INSTALL_STALL);
        assert_eq!(ssh.connect("abc123", false).err(), Some(Unreached::Answered(ProxyStatus::Unknown)));
        assert!(nothing_kept(&ssh));
    }

    /// The wait for the status line stands still while a question is
    /// open, and runs out once none is.
    #[test]
    fn the_status_wait_pauses_while_a_question_is_open() {
        use std::io::Write as _;
        let wait = Duration::from_millis(300);
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        let asking = AtomicBool::new(true);
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(900));
            theirs.write_all(b"{\"status\":\"ready\"}\n").unwrap();
            theirs
        });
        let status = status_line("devbox", &mut ours, wait, &asking).expect("not out of time while asked");
        assert_eq!(status, ProxyStatus::Ready);
        let _theirs = writer.join().unwrap();
        asking.store(false, Ordering::Release);
        let started = std::time::Instant::now();
        assert!(status_line("devbox", &mut ours, wait, &asking).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
