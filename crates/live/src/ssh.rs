//! Another host for the window, on this one (spec/remote.md RM4):
//! an `sshd` of the test's own on a free port of 127.0.0.1, its own keys,
//! and a client configuration that names it `molftest`. The window's `ssh`
//! is a wrapper first on its `PATH` that reads that configuration — `ssh`
//! takes `~/.ssh` from the password database, not from `$HOME`, so a test
//! cannot put it there.
//!
//! The far side has a home of its own under the test's root, where the
//! window expects `molf-server` (D202), and the directories of its daemon
//! are the test's too: `sshd` runs every command through a script that adds
//! them to `proxy`, so the test never meets the person's own daemon in
//! `/tmp/molf-UID`.

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
};

use molf_platform::Dirs;

use crate::procs::Proc;

pub struct Sshd {
    _sshd: Proc,
    /// The directory with the `ssh` wrapper, for the window's `PATH`.
    pub bin: PathBuf,
    /// The far side's home: `.molf/server/<build>/molf-server` lives here.
    pub home: PathBuf,
    /// The far daemon's directories.
    pub dirs: Dirs,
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
    /// Started under `root`, with `server` — this build's `molf-server` —
    /// put where the window looks for it on the far side.
    pub fn start(root: &Path, server: &Path) -> Sshd {
        Self::start_with(root, server, "")
    }

    /// [`start`], the client's key behind `passphrase`: `ssh` then asks
    /// for it, through the window's `SSH_ASKPASS`.
    pub fn start_with(root: &Path, server: &Path, passphrase: &str) -> Sshd {
        let ssh = root.join("ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let (host_key, user_key) = (ssh.join("host_key"), ssh.join("id"));
        keygen(&host_key, "");
        keygen(&user_key, passphrase);
        std::fs::copy(user_key.with_extension("pub"), ssh.join("authorized_keys")).unwrap();

        let home = root.join("far-home");
        // The far daemon's directories, short: a socket path is capped.
        let dirs = Dirs::new(root.join("far-c"), root.join("far-s"), root.join("far-r"));
        let build = String::from_utf8(Command::new(server).arg("version").output().unwrap().stdout).unwrap();
        let place = home.join(".molf/server").join(build.trim());
        std::fs::create_dir_all(&place).unwrap();
        std::fs::copy(server, place.join("molf-server")).unwrap();
        // The holder its sessions run under, beside it (holders.md).
        std::fs::copy(server.with_file_name("molf-hold"), place.join("molf-hold")).unwrap();

        // Every command over there: this home, and `proxy` on the test's
        // directories.
        let flags = dirs.as_args().join(" ");
        let remote = ssh.join("remote");
        write(
            &remote,
            &format!(
                "#!/bin/sh\nexport HOME='{}'\ncmd=$(printf '%s' \"$SSH_ORIGINAL_COMMAND\" | sed 's|proxy|proxy {flags}|')\nexec /bin/sh -c \"$cmd\"\n",
                home.display()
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
        Sshd { _sshd: sshd, bin, home, dirs }
    }
}

impl Drop for Sshd {
    /// The far daemon goes with the test, as this machine's does.
    fn drop(&mut self) {
        let server = self.home.join(".molf/server");
        let Some(found) = std::fs::read_dir(&server).ok().and_then(|mut d| d.next()).and_then(Result::ok) else {
            return;
        };
        let _ = Command::new(found.path().join("molf-server")).arg("stop").args(self.dirs.as_args()).output();
    }
}
