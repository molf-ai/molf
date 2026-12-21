//! Another host for the window, on this one:
//! an `sshd` of the test's own on a free port of 127.0.0.1, its own keys,
//! and a client configuration that names it `molftest`. The window's `ssh`
//! is a wrapper first on its `PATH` that reads that configuration — `ssh`
//! takes `~/.ssh` from the password database, not from `$HOME`, so a test
//! cannot put it there.
//!
//! The far side has a home of its own under the host's root, where the
//! window expects `molf-server`, and the directories of its daemon
//! are the test's too: `sshd` runs every command through a script that adds
//! them to `proxy`, so the test never meets the person's own daemon in
//! `/tmp/molf-UID`. Its `PATH` leaves out every directory with a
//! `molf-server` in it: a person who tests molf has it installed, and the
//! window would find that one over there.

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
};

use molf_platform::Dirs;

use crate::procs::Proc;

pub struct Sshd {
    _sshd: Proc,
    /// Everything of the host; gone with it.
    root: PathBuf,
    /// The `molf-server` it stands for, `molf-hold` beside it.
    server: PathBuf,
    /// Its keys (`id` is the client's) and the client's `config`.
    pub ssh: PathBuf,
    /// The directory with the `ssh` wrapper, for the window's `PATH`.
    pub bin: PathBuf,
    /// The far side's home: `.molf/server/<build>/molf-server` lives here.
    pub home: PathBuf,
    /// The far daemon's directories.
    pub dirs: Dirs,
}

/// How this build's `molf-server` is there before the window comes.
pub enum Server {
    /// Where a window puts it.
    Put,
    /// On the far side's `PATH`, as a package puts it.
    Installed,
    /// Not at all.
    Missing,
}

/// What `ssh` knows the far side by.
pub const HOST: &str = "molftest";

fn tool(name: &str) -> PathBuf {
    let out = Command::new("sh").arg("-c").arg(format!("command -v {name}")).output().expect("sh runs");
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(!path.is_empty(), "no {name} on PATH");
    // sshd re-executes itself and wants its own absolute path.
    std::fs::canonicalize(path).expect("a real path")
}

fn write(path: &Path, text: &str, mode: u32) {
    std::fs::write(path, text).expect("the root is writable");
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, mode);
    std::fs::set_permissions(path, permissions).unwrap();
}

fn keygen(path: &Path, passphrase: &str) {
    let made = Command::new(tool("ssh-keygen"))
        .args(["-q", "-t", "ed25519", "-N", passphrase, "-f"])
        .arg(path)
        .status()
        .expect("ssh-keygen runs");
    assert!(made.success());
}

/// A copy of the key at `from`, at `to` and behind `passphrase`: the same
/// way in, asked for.
pub fn locked_copy(from: &Path, to: &Path, passphrase: &str) {
    std::fs::copy(from, to).expect("the key is readable");
    let mut permissions = std::fs::metadata(to).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o600);
    std::fs::set_permissions(to, permissions).unwrap();
    let locked = Command::new(tool("ssh-keygen"))
        .args(["-q", "-p", "-P", "", "-N", passphrase, "-f"])
        .arg(to)
        .status()
        .expect("ssh-keygen runs");
    assert!(locked.success());
}

impl Sshd {
    /// A host with `server`, the `molf-server` under test, on it as `there`
    /// says.
    pub fn start(server: &Path, there: Server) -> Sshd {
        Self::start_with(server, there, "")
    }

    /// [`Sshd::start`], the client's key behind `passphrase`: `ssh` then asks
    /// for it, through the window's `SSH_ASKPASS`.
    pub fn start_with(server: &Path, there: Server, passphrase: &str) -> Sshd {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SERIAL: AtomicU32 = AtomicU32::new(0);
        // Short: a socket path is capped, and the far daemon's is under it.
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let root = PathBuf::from(format!("/tmp/molf-far-{}-{serial}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ssh = root.join("ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let (host_key, user_key) = (ssh.join("host_key"), ssh.join("id"));
        keygen(&host_key, "");
        keygen(&user_key, passphrase);
        std::fs::copy(user_key.with_extension("pub"), ssh.join("authorized_keys")).unwrap();

        let home = root.join("far-home");
        std::fs::create_dir_all(&home).unwrap();
        let dirs = Dirs::new(root.join("far-c"), root.join("far-s"), root.join("far-r"));
        let installed = root.join("installed");
        std::fs::create_dir_all(&installed).unwrap();
        let place = match there {
            Server::Put => Some(put_place(server, &home)),
            Server::Installed => Some(installed.clone()),
            Server::Missing => None,
        };
        if let Some(place) = place {
            std::fs::create_dir_all(&place).unwrap();
            // The holder its sessions run under, beside it.
            for name in ["molf-server", "molf-hold"] {
                std::fs::copy(server.with_file_name(name), place.join(name)).unwrap();
            }
        }

        // Every command over there: this home, this `PATH`, and `proxy` on
        // the test's directories.
        let flags = dirs.as_args().join(" ");
        let here = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::split_paths(&here).filter(|dir| !dir.join("molf-server").exists());
        let path = std::env::join_paths(std::iter::once(installed).chain(path)).expect("entries of a PATH");
        let remote = ssh.join("remote");
        write(
            &remote,
            &format!(
                "#!/bin/sh\nexport HOME='{}'\nexport PATH='{}'\ncmd=$(printf '%s' \"$SSH_ORIGINAL_COMMAND\" | sed 's|proxy|proxy {flags}|')\nexec /bin/sh -c \"$cmd\"\n",
                home.display(),
                path.display()
            ),
            0o755,
        );

        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let config = ssh.join("sshd_config");
        write(
            &config,
            &format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nAuthorizedKeysFile {}\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\nStrictModes no\nPidFile {}\nForceCommand {}\n",
                host_key.display(),
                ssh.join("authorized_keys").display(),
                ssh.join("sshd.pid").display(),
                remote.display(),
            ),
            0o600,
        );
        let sshd = Proc::spawn("sshd", Command::new(tool("sshd")).arg("-D").arg("-e").arg("-f").arg(&config));

        let client = ssh.join("config");
        let user = std::env::var("USER").unwrap_or_default();
        write(
            &client,
            &format!(
                "Host {HOST}\n  HostName 127.0.0.1\n  Port {port}\n  User {user}\n  IdentityFile {}\n  IdentitiesOnly yes\n  StrictHostKeyChecking no\n  UserKnownHostsFile /dev/null\n  LogLevel ERROR\n",
                user_key.display()
            ),
            0o600,
        );
        let bin = root.join("ssh-bin");
        std::fs::create_dir_all(&bin).unwrap();
        write(
            &bin.join("ssh"),
            &format!("#!/bin/sh\nexec {} -F {} \"$@\"\n", tool("ssh").display(), client.display()),
            0o755,
        );
        // Listening before the window tries.
        crate::wait_until("sshd listening", crate::SOON, || {
            std::net::TcpStream::connect(("127.0.0.1", port)).ok().map(drop)
        });
        Sshd { _sshd: sshd, root, server: server.to_path_buf(), ssh, bin, home, dirs }
    }

    /// Where a window puts this build's server over there.
    pub fn put_server(&self) -> PathBuf {
        put_place(&self.server, &self.home).join("molf-server")
    }

    /// Writes the far daemon's `daemon.json`, before it starts. Without a
    /// name in it the far side calls itself as this machine does.
    pub fn daemon_json(&self, json: &str) {
        std::fs::create_dir_all(&self.dirs.config).expect("the root is writable");
        std::fs::write(self.dirs.daemon_file(), json).expect("the root is writable");
    }

    /// Waits until the window's `proxy` started a daemon over there.
    pub fn wait_daemon(&self) {
        crate::wait_until("a daemon over ssh", crate::STARTUP, || self.dirs.socket().exists().then_some(()));
    }
}

fn put_place(server: &Path, home: &Path) -> PathBuf {
    let version = Command::new(server).arg("version").output().expect("the server under test runs");
    let build = String::from_utf8(version.stdout).expect("a build id is text");
    home.join(".molf/server").join(build.trim())
}

impl Drop for Sshd {
    /// The far daemon goes with the test, as this machine's does.
    fn drop(&mut self) {
        let _ = Command::new(&self.server).arg("stop").args(self.dirs.as_args()).output();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
