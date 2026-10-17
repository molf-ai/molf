//! The stand's virtual machine: QEMU with KVM, its QMP socket, and ssh into
//! the Windows inside. Nothing here knows what runs in the VM.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

/// Where the stand keeps its files: the ISO, the installers, the base image,
/// the cache disk and the run's overlay. Outside `target/` — the image costs
/// an hour and must survive `cargo clean` and every worktree shares it.
pub struct Home {
    pub dir: PathBuf,
}

impl Home {
    pub fn new() -> Result<Self, String> {
        let dir = match std::env::var_os("MOLF_WINDOWS_HOME") {
            Some(dir) => PathBuf::from(dir),
            None => {
                let cache = std::env::var_os("XDG_CACHE_HOME")
                    .map(PathBuf::from)
                    .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
                    .ok_or("neither XDG_CACHE_HOME nor HOME is set")?;
                cache.join("molf-windows")
            }
        };
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self { dir })
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn key(&self) -> PathBuf {
        self.path("id_ed25519")
    }

    /// The pair the image trusts, made on first use.
    pub fn ensure_key(&self) -> Result<(), String> {
        if self.key().exists() {
            return Ok(());
        }
        run(Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "molf-stand", "-f"])
            .arg(self.key()))
    }

    pub fn ssh_port(&self) -> u16 {
        std::env::var("MOLF_WINDOWS_SSH_PORT").ok().and_then(|port| port.parse().ok()).unwrap_or(52022)
    }

    pub fn ssh(&self) -> Ssh {
        Ssh { key: self.key(), port: self.ssh_port() }
    }
}

/// What the VM boots from and with.
pub struct Disks<'a> {
    /// The system disk: the base image while it is built, a throwaway
    /// overlay over it for a run.
    pub system: &'a Path,
    /// UEFI variables that go with `system`: the boot entry Windows Setup
    /// writes lives there, not on the disk.
    pub vars: &'a Path,
    /// The cache disk, M: inside — cargo, rustup, `target/`.
    pub cache: Option<&'a Path>,
    /// The Windows ISO and the answers, for the install only.
    pub install: Option<(&'a Path, &'a Path)>,
    /// A disposable system disk can skip flushing to the host.
    pub unsafe_cache: bool,
}

pub struct Vm {
    qmp: PathBuf,
    pid: PathBuf,
}

/// OVMF from the dev shell (nix/shell.nix, `MOLF_OVMF`).
fn ovmf(name: &str) -> Result<PathBuf, String> {
    let dir = std::env::var_os("MOLF_OVMF").ok_or("MOLF_OVMF is not set; run this from `nix develop`")?;
    Ok(PathBuf::from(dir).join(name))
}

pub fn fresh_vars(to: &Path) -> Result<(), String> {
    let from = ovmf("OVMF_VARS.fd")?;
    std::fs::copy(&from, to).map_err(|e| format!("{}: {e}", from.display()))?;
    let mut permissions = std::fs::metadata(to).map_err(|e| e.to_string())?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(to, permissions).map_err(|e| e.to_string())
}

impl Vm {
    /// The VM that `home` says is running, if it is.
    pub fn running(home: &Home) -> Option<Self> {
        let vm = Self { qmp: home.path("qmp.sock"), pid: home.path("qemu.pid") };
        vm.alive().then_some(vm)
    }

    pub fn start(home: &Home, disks: &Disks) -> Result<Self, String> {
        if Self::running(home).is_some() {
            return Err("the stand's VM is already running (`cargo xtask windows down` stops it)".into());
        }
        let cpus = std::env::var("MOLF_WINDOWS_CPUS").unwrap_or_else(|_| "16".into());
        let memory = std::env::var("MOLF_WINDOWS_MEMORY").unwrap_or_else(|_| "24G".into());
        let vm = Self { qmp: home.path("qmp.sock"), pid: home.path("qemu.pid") };
        let _ = std::fs::remove_file(&vm.qmp);
        let _ = std::fs::remove_file(&vm.pid);

        let mut qemu = Command::new("qemu-system-x86_64");
        qemu.args(["-name", "molf-windows", "-machine", "q35,accel=kvm"])
            // The Hyper-V enlightenments Windows looks for under KVM: without
            // them its timer and spinlocks cost a guest that compiles a
            // third more.
            .args([
                "-cpu",
                "host,hv_relaxed,hv_vapic,hv_spinlocks=0x1fff,hv_time,hv_vpindex,hv_synic,hv_stimer,hv_frequencies,hv_tlbflush,hv_ipi",
            ])
            .args(["-smp", &cpus, "-m", &memory])
            .arg("-drive")
            .arg(format!("if=pflash,format=raw,readonly=on,file={}", ovmf("OVMF_CODE.fd")?.display()))
            .arg("-drive")
            .arg(format!("if=pflash,format=raw,file={}", disks.vars.display()))
            // AHCI and e1000e: Windows has the drivers inbox, so Setup needs
            // no virtio disk loaded from a third CD.
            .args(["-device", "ahci,id=ahci"])
            .arg("-drive")
            .arg(format!(
                "if=none,id=system,format=qcow2,discard=unmap,cache={},file={}",
                if disks.unsafe_cache { "unsafe" } else { "writeback" },
                disks.system.display()
            ))
            .args(["-device", "ide-hd,drive=system,bus=ahci.0,bootindex=1"]);
        if let Some(cache) = disks.cache {
            qemu.arg("-drive")
                .arg(format!("if=none,id=cache,format=qcow2,discard=unmap,cache=writeback,file={}", cache.display()))
                .args(["-device", "ide-hd,drive=cache,bus=ahci.1"]);
        }
        if let Some((iso, answers)) = disks.install {
            qemu.arg("-drive")
                .arg(format!("if=none,id=setup,media=cdrom,readonly=on,file={}", iso.display()))
                .args(["-device", "ide-cd,drive=setup,bus=ahci.2,bootindex=0"])
                .arg("-drive")
                .arg(format!("if=none,id=answers,media=cdrom,readonly=on,file={}", answers.display()))
                .args(["-device", "ide-cd,drive=answers,bus=ahci.3"]);
        }
        qemu.arg("-netdev")
            // ssh, and the daemon's port for a phone on this host (`phone`).
            .arg(format!(
                "user,id=net,hostfwd=tcp:127.0.0.1:{}-:22,hostfwd=tcp:127.0.0.1:{PHONE_PORT}-:7337",
                home.ssh_port()
            ))
            .args(["-device", "e1000e,netdev=net"])
            .args(["-device", "qemu-xhci", "-device", "usb-tablet"])
            // A sound card with a microphone, for dictation through WASAPI
            // (`windows-live`): the `none` backend plays nothing on this host
            // and records zeros, so the stand hears silence and says so.
            .args(["-audiodev", "none,id=sound", "-device", "ich9-intel-hda", "-device", "hda-micro,audiodev=sound"])
            .args(["-vga", "std", "-display", "none"])
            .args(["-rtc", "base=utc"])
            .arg("-qmp")
            .arg(format!("unix:{},server=on,wait=off", vm.qmp.display()))
            .arg("-pidfile")
            .arg(&vm.pid)
            .arg("-serial")
            .arg(format!("file:{}", home.path("serial.log").display()))
            .arg("-daemonize");
        let output = qemu.stdin(Stdio::null()).output().map_err(|e| format!("qemu-system-x86_64: {e}"))?;
        if !output.status.success() {
            return Err(format!("qemu did not start: {}", String::from_utf8_lossy(&output.stderr).trim()));
        }
        Ok(vm)
    }

    fn pid(&self) -> Option<i32> {
        std::fs::read_to_string(&self.pid).ok()?.trim().parse().ok()
    }

    pub fn alive(&self) -> bool {
        self.pid().is_some_and(|pid| Path::new(&format!("/proc/{pid}")).exists())
    }

    /// One QMP command on a connection of its own: QEMU serves one client at
    /// a time, and a held connection would lock out a second `cargo xtask`.
    pub fn qmp(&self, command: &str, arguments: Value) -> Result<Value, String> {
        let stream = UnixStream::connect(&self.qmp).map_err(|e| format!("QMP {}: {e}", self.qmp.display()))?;
        stream.set_read_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
        let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let mut next = |reader: &mut BufReader<UnixStream>| -> Result<Value, String> {
            loop {
                line.clear();
                if reader.read_line(&mut line).map_err(|e| format!("QMP: {e}"))? == 0 {
                    return Err("QMP closed".into());
                }
                let value: Value = serde_json::from_str(&line).map_err(|e| format!("QMP: {e}: {line}"))?;
                // Events arrive between the replies; only replies answer.
                if value.get("event").is_none() {
                    return Ok(value);
                }
            }
        };
        next(&mut reader)?; // the greeting
        for (execute, args) in [("qmp_capabilities", json!({})), (command, arguments)] {
            writeln!(writer, "{}", json!({ "execute": execute, "arguments": args })).map_err(|e| e.to_string())?;
            let reply = next(&mut reader)?;
            if let Some(error) = reply.get("error") {
                return Err(format!("QMP {execute}: {error}"));
            }
            if execute == command {
                return Ok(reply["return"].clone());
            }
        }
        unreachable!()
    }

    pub fn send_key(&self, key: &str) -> Result<(), String> {
        self.qmp("send-key", json!({ "keys": [{ "type": "qcode", "data": key }] })).map(drop)
    }

    /// The screen as the VM shows it, from outside: the evidence when what
    /// runs inside cannot say anything.
    pub fn screenshot(&self, to: &Path) -> Result<(), String> {
        self.qmp("screendump", json!({ "filename": to.to_string_lossy(), "format": "png" })).map(drop)
    }

    /// The screen as pixels, through a PPM file — the one format QEMU writes
    /// that needs no decoder.
    pub fn screen(&self, scratch: &Path) -> Result<Screen, String> {
        self.qmp("screendump", json!({ "filename": scratch.to_string_lossy(), "format": "ppm" }))?;
        Screen::read(scratch)
    }

    /// The ACPI power button: Windows shuts down the way a person's does.
    pub fn power_button(&self) -> Result<(), String> {
        self.qmp("system_powerdown", json!({})).map(drop)
    }

    pub fn kill(&self) {
        let _ = self.qmp("quit", json!({}));
    }

    pub fn wait_gone(&self, timeout: Duration) -> bool {
        let start = Instant::now();
        while self.alive() {
            if start.elapsed() > timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        true
    }

    /// Off, politely first: a run's overlay is thrown away anyway, but the
    /// cache disk is not, and NTFS wants its journal closed.
    pub fn stop(&self, ssh: &Ssh) {
        if !self.alive() {
            return;
        }
        let _ = ssh.output("shutdown /s /t 0 /f");
        if self.wait_gone(Duration::from_secs(120)) {
            return;
        }
        let _ = self.power_button();
        if !self.wait_gone(Duration::from_secs(60)) {
            self.kill();
            self.wait_gone(Duration::from_secs(10));
        }
    }
}

/// A frame of the VM's screen, RGB.
pub struct Screen {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl Screen {
    fn read(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // "P6\n<w> <h>\n255\n" then the pixels.
        let mut fields = Vec::new();
        let mut at = 0;
        while fields.len() < 4 {
            while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
                at += 1;
            }
            let begin = at;
            while bytes.get(at).is_some_and(|b| !b.is_ascii_whitespace()) {
                at += 1;
            }
            fields.push(String::from_utf8_lossy(&bytes[begin..at]).into_owned());
        }
        let (Ok(width), Ok(height)) = (fields[1].parse::<usize>(), fields[2].parse::<usize>()) else {
            return Err(format!("{}: not a PPM", path.display()));
        };
        let rgb = bytes.get(at + 1..).unwrap_or_default().to_vec();
        if fields[0] != "P6" || rgb.len() < width * height * 3 {
            return Err(format!("{}: not a PPM", path.display()));
        }
        Ok(Self { width, height, rgb })
    }

    fn lit(&self, x: usize, y: usize) -> bool {
        let at = (y * self.width + x) * 3;
        self.rgb[at..at + 3].iter().any(|channel| *channel > 96)
    }

    /// The firmware console with one line of text at the top and nothing
    /// else: how the loader's prompt looks, and nothing before or after it
    /// does — the firmware's logo and Windows' sit in the middle.
    pub fn shows_boot_prompt(&self) -> bool {
        let band = 48.min(self.height);
        let mut top = 0;
        let mut rest = 0;
        for y in (0..self.height).step_by(2) {
            for x in (0..self.width).step_by(2) {
                if self.lit(x, y) {
                    if y < band { top += 1 } else { rest += 1 }
                }
            }
        }
        top > 40 && rest < 20
    }
}

/// Where this host reaches the stand's daemon on its network card, port
/// 7337 there (`windows-live phone`).
pub const PHONE_PORT: u16 = 52337;

/// ssh into the VM. Its own options only — `-F /dev/null` keeps the person's
/// `~/.ssh/config` (a `ControlMaster`, a `Host *`) out of it — and the host
/// key is not remembered: every run is a new machine with the same key.
#[derive(Clone)]
pub struct Ssh {
    key: PathBuf,
    port: u16,
}

impl Ssh {
    fn options(&self, command: &mut Command, port_flag: &str) {
        command
            .args(["-F", "/dev/null", "-i"])
            .arg(&self.key)
            .args([port_flag, &self.port.to_string()])
            .args(["-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR"])
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15"]);
    }

    pub fn command(&self, remote: &str) -> Command {
        let mut ssh = Command::new("ssh");
        self.options(&mut ssh, "-p");
        ssh.arg("molf@127.0.0.1").arg(remote);
        ssh
    }

    /// A command in the VM's `cmd.exe`, its output captured.
    pub fn output(&self, remote: &str) -> Result<Output, String> {
        self.command(remote).stdin(Stdio::null()).output().map_err(|e| format!("ssh: {e}"))
    }

    /// A command whose output goes to ours; its exit code comes back.
    pub fn status(&self, remote: &str) -> Result<i32, String> {
        let status = self.command(remote).stdin(Stdio::null()).status().map_err(|e| format!("ssh: {e}"))?;
        Ok(status.code().unwrap_or(-1))
    }

    pub fn check(&self, remote: &str) -> Result<(), String> {
        match self.status(remote)? {
            0 => Ok(()),
            code => Err(format!("in the VM, `{remote}` exited with {code}")),
        }
    }

    pub fn put(&self, local: &Path, remote: &str) -> Result<(), String> {
        let mut scp = Command::new("scp");
        self.options(&mut scp, "-P");
        scp.arg("-q").arg(local).arg(format!("molf@127.0.0.1:/{remote}"));
        run(&mut scp)
    }

    /// A file from the VM, `remote` with forward slashes.
    pub fn get(&self, remote: &str, local: &Path) -> Result<(), String> {
        let mut scp = Command::new("scp");
        self.options(&mut scp, "-P");
        scp.arg("-q").arg(format!("molf@127.0.0.1:/{remote}")).arg(local);
        run(&mut scp)
    }

    pub fn ready(&self) -> bool {
        self.output("echo ready").is_ok_and(|out| out.status.success())
    }

    /// Waits for sshd, calling `meanwhile` between attempts — a screenshot,
    /// a key press — until `timeout`.
    pub fn wait(&self, timeout: Duration, mut meanwhile: impl FnMut(Duration)) -> Result<(), String> {
        let start = Instant::now();
        loop {
            if self.ready() {
                return Ok(());
            }
            if start.elapsed() > timeout {
                return Err(format!("no ssh into the VM after {}s", timeout.as_secs()));
            }
            meanwhile(start.elapsed());
            std::thread::sleep(Duration::from_secs(5));
        }
    }
}

pub fn run(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command.stdin(Stdio::null()).output().map_err(|e| format!("{program}: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{program} failed: {}{}",
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}
