//! The local socket every molf process speaks over: the daemon's and the
//! ssh proxy's. AF_UNIX on every system — on Windows through
//! `uds_windows`, since std has none there — so a connection has the same
//! readiness, the same half-close and the same path in the runtime
//! directory everywhere (spec/windows.md, slice 2). Named pipes were the
//! alternative and fell: a DACL to get right, a name anybody can squat,
//! reachable over SMB, instances made by hand, and no half-close.

#[cfg(unix)]
pub use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(windows)]
pub use uds_windows::{UnixListener, UnixStream};

/// A listener at `path` that only this user may connect to. On Unix the
/// file says so (`0600`) — though not before `bind` returns: the directory
/// it is in must be private already, and that is what keeps others out in
/// the moment between. On Windows the runtime directory is in the profile,
/// and its ACL is the whole story.
pub fn bind_private(path: &std::path::Path) -> std::io::Result<UnixListener> {
    let listener = UnixListener::bind(path)?;
    #[cfg(unix)]
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(listener)
}

/// What `poll` waits on: a descriptor on Unix, a `SOCKET` on Windows.
#[cfg(unix)]
pub type RawSocket = std::os::fd::RawFd;
#[cfg(windows)]
pub type RawSocket = std::os::windows::io::RawSocket;

/// The raw socket under anything that has one — a unix socket, a TCP
/// stream or listener.
#[cfg(unix)]
pub fn raw(socket: &impl std::os::fd::AsRawFd) -> RawSocket {
    socket.as_raw_fd()
}

#[cfg(windows)]
pub fn raw(socket: &impl std::os::windows::io::AsRawSocket) -> RawSocket {
    socket.as_raw_socket()
}

/// A connected pair. `socketpair` on Unix; on Windows, which has no
/// `socketpair` for AF_UNIX, a listener on a fresh path in the temporary
/// directory that lives only until the other end is accepted.
#[cfg(unix)]
pub fn pair() -> std::io::Result<(UnixStream, UnixStream)> {
    UnixStream::pair()
}

#[cfg(windows)]
pub fn pair() -> std::io::Result<(UnixStream, UnixStream)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "molf-pair-{}-{}-{nonce}.sock",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let listener = UnixListener::bind(&path)?;
    // A connect completes once the listener's backlog has it, before the
    // accept: one thread is enough.
    let connected = UnixStream::connect(&path);
    let accepted = connected.as_ref().ok().map(|_| listener.accept());
    let _ = std::fs::remove_file(&path);
    let near = connected?;
    let (far, _) = accepted.expect("connected")?;
    Ok((near, far))
}

/// Starts `command` with `socket` as its standard input and output; its
/// error output and the rest stay the command's to set. The command is
/// consumed: kept, its copies of `socket` would hide the child going away.
///
/// On Windows, where a socket cannot be a child's standard handle, the child
/// gets pipes and two threads copy between them and `socket`, each end
/// passed on as an end — the child sees its input close, the socket its
/// peer's half-close — so neither side notices the threads between. If they
/// cannot be started, the child is ended and waited for.
pub fn spawn_joined(mut command: std::process::Command, socket: UnixStream) -> std::io::Result<std::process::Child> {
    #[cfg(unix)]
    {
        use std::{os::fd::OwnedFd, process::Stdio};
        let input = socket.try_clone()?;
        command.stdin(Stdio::from(OwnedFd::from(input))).stdout(Stdio::from(OwnedFd::from(socket)));
        command.spawn()
    }
    #[cfg(windows)]
    {
        use std::process::Stdio;
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn()?;
        drop(command);
        if let Err(error) = pour(&mut child, socket) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(child)
    }
}

#[cfg(windows)]
fn pour(child: &mut std::process::Child, socket: UnixStream) -> std::io::Result<()> {
    use std::io;
    let (Some(mut input), Some(mut output)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::Error::other("a child without pipes"));
    };
    let mut reading = socket.try_clone()?;
    let mut writing = socket;
    std::thread::Builder::new().name("joined-in".into()).spawn(move || {
        let _ = io::copy(&mut reading, &mut input);
    })?;
    std::thread::Builder::new().name("joined-out".into()).spawn(move || {
        let _ = io::copy(&mut output, &mut writing);
        let _ = writing.shutdown(std::net::Shutdown::Write);
    })?;
    Ok(())
}

/// Waits until any of `sockets` is readable — data, a connection to accept,
/// or the peer's end — or `timeout` passes; `None` waits for ever. Says which
/// are. An interrupted wait is an empty answer, not an error.
pub fn poll(sockets: &[RawSocket], timeout: Option<std::time::Duration>) -> std::io::Result<Vec<bool>> {
    let millis = timeout.map_or(-1, |t| t.as_millis().min(i32::MAX as u128 - 1) as i32);
    #[cfg(unix)]
    {
        let mut fds: Vec<libc::pollfd> =
            sockets.iter().map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
        // SAFETY: a live array of pollfd of the length given.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) };
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                return Ok(vec![false; sockets.len()]);
            }
            return Err(error);
        }
        Ok(fds.iter().map(|fd| fd.revents != 0).collect())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Networking::WinSock::{
            POLLRDNORM, SOCKET, SOCKET_ERROR, WSAEINTR, WSAGetLastError, WSAPOLLFD, WSAPoll,
        };
        let mut fds: Vec<WSAPOLLFD> =
            sockets.iter().map(|&fd| WSAPOLLFD { fd: fd as SOCKET, events: POLLRDNORM, revents: 0 }).collect();
        // SAFETY: a live array of WSAPOLLFD of the length given.
        let ready = unsafe { WSAPoll(fds.as_mut_ptr(), fds.len() as u32, millis) };
        if ready == SOCKET_ERROR {
            // SAFETY: reads the calling thread's last socket error.
            let code = unsafe { WSAGetLastError() };
            if code == WSAEINTR {
                return Ok(vec![false; sockets.len()]);
            }
            return Err(std::io::Error::from_raw_os_error(code));
        }
        Ok(fds.iter().map(|fd| fd.revents != 0).collect())
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    /// A child joined to a socket reads from it and writes to it, and the
    /// end of either side reaches the other: `cat` echoes, sees the input
    /// close, and its own end reads as the end of the stream.
    #[test]
    fn a_joined_child_talks_over_the_socket_and_its_end_is_heard() {
        let (mut ours, theirs) = super::pair().unwrap();
        #[cfg(unix)]
        let cat = std::process::Command::new("cat");
        // Git for Windows' `cat`; the stand has it (TS11).
        #[cfg(windows)]
        let cat = std::process::Command::new(r"C:\Program Files\Git\usr\bin\cat.exe");
        let mut child = super::spawn_joined(cat, theirs).unwrap();
        ours.write_all(b"echo").unwrap();
        ours.shutdown(std::net::Shutdown::Write).unwrap();
        let mut got = Vec::new();
        ours.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"echo");
        assert!(child.wait().unwrap().success());
    }

    /// Both ends carry bytes, and a half-close is seen by the other end as
    /// the end of the stream — what the ssh proxy's relay rests on.
    #[test]
    fn a_pair_carries_bytes_and_a_half_close() {
        let (mut a, mut b) = super::pair().unwrap();
        a.write_all(b"ping").unwrap();
        a.shutdown(std::net::Shutdown::Write).unwrap();
        let mut got = Vec::new();
        b.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"ping");
        b.write_all(b"pong").unwrap();
        let mut back = [0u8; 4];
        a.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"pong");
    }
}

/// How long bytes sent over TCP may stay unacknowledged by the other
/// machine before the connection is given up, and what an idle one is
/// probed with ([`notice_a_dead_link`]). A quarter of a minute: a tunnel
/// or a lift is shorter, and what a person typed into a link that died is
/// worth sending again for a minute and a half (`molf-client`'s typist,
/// D361).
pub const UNANSWERED: std::time::Duration = std::time::Duration::from_secs(15);

/// An idle connection is probed after this long, and the probe looked
/// for after [`PROBE_EVERY`]: rarely enough that a phone's radio sleeps
/// between, often enough that a screen nobody updates any more is not
/// looked at for minutes. A dead idle link ends at the sum of the two —
/// with the user timeout set the kernel ends it at the first look that
/// finds a probe unanswered and the timeout passed, whatever the count of
/// probes says, so none is set.
const PROBE_AFTER: std::time::Duration = std::time::Duration::from_secs(30);
const PROBE_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// Tells the kernel to give up a TCP connection whose other end stopped
/// answering — the link died, the phone left the network — within
/// [`UNANSWERED`], instead of in the quarter of an hour its retransmission
/// takes by default: the next read or write fails, and the connection's
/// thread makes it again.
///
/// This is where a dead link is visible. TCP knows whether the other
/// machine acknowledged its bytes; nothing above it does — a WebSocket
/// ping waits behind whatever is being sent, and silence while megabytes
/// cross a slow link looks the same as silence from a dead one (D362).
/// `TCP_USER_TIMEOUT` is "bytes sent and not acknowledged for this long"
/// (RFC 5482, tcp(7)); keepalive probes give an idle connection bytes to
/// have acknowledged, and with the user timeout set it is that timeout,
/// not the probe count, that ends it: an idle link that died is gone 35
/// seconds after its last byte.
///
/// Linux and Android. Elsewhere this does nothing and the system's own
/// patience stands: macOS and Windows have their options for it
/// (`TCP_RXT_CONNDROPTIME`, `TCP_MAXRT`), unset here until somebody can
/// run them — the phone, whose link it mostly is, is covered from its own
/// end. A window's link to another host is `ssh`'s own TCP, and `ssh`'s
/// to watch (`ServerAliveInterval`).
pub fn notice_a_dead_link(stream: &std::net::TcpStream) -> std::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        let set = |level: libc::c_int, option: libc::c_int, value: libc::c_int| {
            // SAFETY: a socket we hold, an int of ours, and its size.
            let rc = unsafe {
                libc::setsockopt(
                    stream.as_raw_fd(),
                    level,
                    option,
                    std::ptr::from_ref(&value).cast(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                )
            };
            if rc == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
        };
        set(libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1)?;
        set(libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, PROBE_AFTER.as_secs() as libc::c_int)?;
        set(libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, PROBE_EVERY.as_secs() as libc::c_int)?;
        set(libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT, UNANSWERED.as_millis() as libc::c_int)?;
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = stream;
    Ok(())
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
mod dead_link_tests {
    use std::os::fd::AsRawFd;

    use super::*;

    fn option(stream: &std::net::TcpStream, level: libc::c_int, option: libc::c_int) -> libc::c_int {
        let mut value: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: a socket we hold, an int of ours, and its size.
        let rc = unsafe {
            libc::getsockopt(stream.as_raw_fd(), level, option, std::ptr::from_mut(&mut value).cast(), &mut size)
        };
        assert_eq!(rc, 0);
        value
    }

    /// The kernel is told, and says so back.
    #[test]
    fn the_kernel_is_told_how_long_a_silent_peer_is_waited_for() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        notice_a_dead_link(&stream).unwrap();
        assert_eq!(option(&stream, libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT), 15_000);
        assert_ne!(option(&stream, libc::SOL_SOCKET, libc::SO_KEEPALIVE), 0);
        assert_eq!(option(&stream, libc::IPPROTO_TCP, libc::TCP_KEEPIDLE), 30);
    }
}
