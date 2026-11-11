//! The Windows stand (spec/windows.md, slice 1): a Windows 11 VM under KVM
//! that `xtask` builds from Microsoft's evaluation ISO and drives over ssh.
//!
//! - `cargo xtask windows-image [--rebuild]` — the base image (image.rs).
//! - `cargo xtask windows-live [filter]` — a fresh VM, this tree in it, the
//!   tests, the VM gone. The steps: `stand` (GPUI's own example and UIA
//!   through the bridge), `layer1` (the workspace's tests over ssh),
//!   `layer3` (the live scenarios on the desktop), `phone` (a phone's core
//!   on this host pairing with the stand's daemon over its network card),
//!   `hosts` (the stand's window reaching this host over Win32-OpenSSH).
//! - `cargo xtask windows-package` — a release build in a fresh VM, packed
//!   as the zip a person unpacks, in `target/windows-package/` (slice 10).
//! - `cargo xtask windows <verb>` — the same pieces by hand, for working on
//!   the port: `up` (a fresh VM that stays), `sync`, `run -- <command>`
//!   (over ssh, Session 0), `desk -- <command>` (in molf's desktop session),
//!   `shot <file.png>`, `ssh`, `down`.
//!
//! Every run boots a throwaway overlay over the base image, so nothing one
//! run leaves in Windows is seen by the next; the cache disk (M: inside —
//! rustup, cargo, `target/`) is the one thing that persists.

mod image;
mod vm;

use std::{
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::{Duration, Instant},
};

use self::vm::{Disks, Home, Ssh, Vm};

pub fn run(task: &str, args: &[String]) -> ExitCode {
    let result = Home::new().and_then(|home| match task {
        "windows-image" => image::run(&home, args),
        "windows-live" => live(&home, args),
        "windows-package" => package(&home),
        _ => by_hand(&home, args),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cargo xtask {task}: {error}");
            ExitCode::FAILURE
        }
    }
}

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn by_hand(home: &Home, args: &[String]) -> Result<(), String> {
    let rest = |from: usize| -> String {
        let words = args.get(from..).unwrap_or_default();
        let words: Vec<&str> = words.iter().map(String::as_str).skip_while(|word| *word == "--").collect();
        words.join(" ")
    };
    match args.first().map(String::as_str) {
        Some("up") => up(home).map(drop),
        Some("down") => {
            if let Some(vm) = Vm::running(home) {
                vm.stop(&home.ssh());
            }
            Ok(())
        }
        Some("sync") => sync(&home.ssh()),
        Some("run") => match home.ssh().status(&in_tree(&rest(1)))? {
            0 => Ok(()),
            code => Err(format!("exited with {code}")),
        },
        Some("desk") => match desk(&home.ssh(), &rest(1), None)? {
            0 => Ok(()),
            code => Err(format!("exited with {code}")),
        },
        Some("shot") => {
            let vm = Vm::running(home).ok_or("the VM is not running")?;
            let to = args.get(1).map_or_else(|| home.path("shot.png"), PathBuf::from);
            let to = std::path::absolute(&to).map_err(|e| e.to_string())?;
            vm.screenshot(&to)?;
            eprintln!("{}", to.display());
            Ok(())
        }
        Some("ssh") => {
            let status = home.ssh().command("").status().map_err(|e| e.to_string())?;
            if status.success() { Ok(()) } else { Err("ssh failed".into()) }
        }
        _ => {
            Err("usage: cargo xtask windows up | down | sync | run -- <cmd> | desk -- <cmd> | shot [file] | ssh".into())
        }
    }
}

/// A fresh VM over the base image, with ssh up and M: mounted.
fn up(home: &Home) -> Result<Vm, String> {
    if !home.path("base.done").exists() {
        return Err("no base image; run `cargo xtask windows-image` first".into());
    }
    let overlay = home.path("run.qcow2");
    let vars = home.path("run.vars.fd");
    let _ = std::fs::remove_file(&overlay);
    vm::run(
        Command::new("qemu-img")
            .args(["create", "-q", "-f", "qcow2", "-F", "qcow2", "-b"])
            .arg(home.path("base.qcow2"))
            .arg(&overlay),
    )?;
    std::fs::copy(home.path("base.vars.fd"), &vars).map_err(|e| e.to_string())?;
    let cache = image::ensure_cache(home)?;
    eprintln!("==> starting the VM");
    let vm = Vm::start(
        home,
        &Disks { system: &overlay, vars: &vars, cache: Some(&cache), install: None, unsafe_cache: true },
    )?;
    let ssh = home.ssh();
    if let Err(error) = ssh.wait(Duration::from_secs(300), |_| {}) {
        let _ = vm.screenshot(&home.path("up.png"));
        vm.kill();
        return Err(error);
    }
    ssh.check("powershell -NoProfile -ExecutionPolicy Bypass -File C:\\stand\\cache.ps1")?;
    // The first MSYS process of a boot sets up what every later one
    // shares. Started over ssh — session 0, inside sshd's job — it left Git's
    // sh dying at start in a pseudoconsole now and then ("fatal error -
    // add_item", errno 1; four cold runs of nine), until one started on the
    // desktop. On a person's machine the first one starts there, and so it
    // does here.
    match desk(&ssh, "\"C:\\Program Files\\Git\\bin\\sh.exe\" -c true", None)? {
        0 => {}
        code => return Err(format!("Git's sh on the desktop exited with {code}")),
    }
    evaluation_left(&ssh);
    Ok(vm)
}

/// The days the evaluation has left (D265: the image is rebuilt when it
/// runs out, and this is the reminder).
fn evaluation_left(ssh: &Ssh) {
    let query = "powershell -NoProfile -Command \"(Get-CimInstance SoftwareLicensingProduct | Where-Object { $_.PartialProductKey -and $_.Name -like 'Windows*' } | Select-Object -First 1).GracePeriodRemaining\"";
    let Ok(out) = ssh.output(query) else { return };
    let Ok(minutes) = String::from_utf8_lossy(&out.stdout).trim().parse::<u64>() else { return };
    let days = minutes / 60 / 24;
    eprintln!("==> Windows evaluation: {days} days left");
    if days < 3 {
        eprintln!("    rebuild the image soon: cargo xtask windows-image --rebuild");
    }
}

/// This tree into C:\molf: what git tracks, plus the three things it does not
/// that the build needs — the Ghostty tree (D82), the patched crates (D271),
/// which the dev shell has just prepared, and molf's ConPTY, fetched here.
/// Modification times travel with the files, so cargo rebuilds only what
/// changed since the last run.
fn sync(ssh: &Ssh) -> Result<(), String> {
    let workspace = workspace();
    vm::run(&mut Command::new(workspace.join("vendor/fetch-conpty.sh")))?;
    let tar_file = std::env::temp_dir().join(format!("molf-windows-tree-{}.tar", std::process::id()));
    let files = Command::new("git")
        .current_dir(&workspace)
        .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
        .output()
        .map_err(|e| format!("git: {e}"))?;
    let mut list = files.stdout;
    // Only files that exist: `ls-files --cached` also names a file deleted
    // in the working tree but not yet in a commit.
    let mut kept = Vec::new();
    for name in list.split(|b| *b == 0).filter(|name| !name.is_empty()) {
        let name = String::from_utf8_lossy(name);
        if workspace.join(name.as_ref()).is_file() {
            kept.extend_from_slice(name.as_bytes());
            kept.push(0);
        }
    }
    list = kept;
    let mut tar = Command::new("tar")
        .current_dir(&workspace)
        .args(["-cf"])
        .arg(&tar_file)
        .args([
            "--null",
            "-T",
            "-",
            "--exclude=.git",
            "--dereference",
            "vendor/ghostty",
            "vendor/crates",
            "vendor/conpty",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("tar: {e}"))?;
    std::io::Write::write_all(tar.stdin.as_mut().expect("piped"), &list).map_err(|e| e.to_string())?;
    drop(tar.stdin.take());
    if !tar.wait().map_err(|e| e.to_string())?.success() {
        return Err("tar of the tree failed".into());
    }
    let result = (|| {
        ssh.put(&tar_file, "C:/stand/tree.tar")?;
        ssh.check("if exist C:\\molf rmdir /s /q C:\\molf")?;
        ssh.check("mkdir C:\\molf && tar -xf C:\\stand\\tree.tar -C C:\\molf && del C:\\stand\\tree.tar")?;
        // The stand's own scripts as this tree has them: the image keeps
        // the ones of the day it was made, which go stale — an `env.cmd`
        // without `MOLF_CONPTY` makes every run take the system's ConPTY.
        for script in ["env.cmd", "bridge.ps1"] {
            ssh.put(&image::scripts().join(script), &format!("C:/stand/{script}"))?;
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&tar_file);
    result
}

/// A command in C:\molf with the stand's environment, for ssh.
fn in_tree(command: &str) -> String {
    format!("call C:\\stand\\env.cmd && cd /d C:\\molf && {command}")
}

/// Runs `command` in molf's desktop session through the bridge
/// (bridge.ps1) and prints its output as it comes; `env` is extra
/// `set NAME=value` lines. Returns the exit code.
fn desk(ssh: &Ssh, command: &str, env: Option<&[(&str, &str)]>) -> Result<i32, String> {
    // A count, not a clock: two jobs of one run must never share a folder.
    static JOBS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let id = format!("{}-{}", std::process::id(), JOBS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let job = format!("C:\\stand\\jobs\\{id}");
    let mut script = String::from("@echo off\r\ncall C:\\stand\\env.cmd\r\ncd /d C:\\molf\r\n");
    for (name, value) in env.unwrap_or_default() {
        script.push_str(&format!("set {name}={value}\r\n"));
    }
    script.push_str(&format!("{command} > \"%~dp0out.log\" 2>&1\r\n"));
    // The redirection first: in `echo 0> file` the digit names a handle,
    // and the file gets "ECHO is off." instead of the code.
    script.push_str("> \"%~dp0exit.tmp\" echo %ERRORLEVEL%\r\nmove /y \"%~dp0exit.tmp\" \"%~dp0exit.txt\" >nul\r\n");
    let local = std::env::temp_dir().join(format!("molf-windows-job-{id}.cmd"));
    std::fs::write(&local, script).map_err(|e| e.to_string())?;
    ssh.check(&format!("mkdir {job}"))?;
    let put = ssh.put(&local, &format!("{}/job.cmd", job.replace('\\', "/")));
    let _ = std::fs::remove_file(&local);
    put?;
    ssh.check(&format!("powershell -NoProfile -ExecutionPolicy Bypass -File C:\\stand\\bridge.ps1 -Job {job}"))?;

    let mut shown = 0usize;
    let code = loop {
        std::thread::sleep(Duration::from_secs(2));
        let out = ssh.output(&format!("type {job}\\out.log 2>nul"))?;
        if out.stdout.len() > shown {
            print!("{}", String::from_utf8_lossy(&out.stdout[shown..]));
            shown = out.stdout.len();
        }
        let exit = ssh.output(&format!("type {job}\\exit.txt 2>nul"))?;
        if let Ok(code) = String::from_utf8_lossy(&exit.stdout).trim().parse::<i32>() {
            let out = ssh.output(&format!("type {job}\\out.log 2>nul"))?;
            if out.stdout.len() > shown {
                print!("{}", String::from_utf8_lossy(&out.stdout[shown..]));
            }
            break code;
        }
    };
    let _ = ssh.output(&format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -File C:\\stand\\bridge.ps1 -Job {job} -Remove"
    ));
    Ok(code)
}

/// `cargo xtask windows-live [filter]`: a fresh VM, the tree, the layers
/// the filter names (all by default), the VM gone. The evidence of a failed
/// run — screenshots, logs — is in `target/windows-live/`.
fn live(home: &Home, args: &[String]) -> Result<(), String> {
    let out = workspace().join("target/windows-live");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let vm = up(home)?;
    let ssh = home.ssh();
    let result = (|| {
        sync(&ssh)?;
        let filter = args.first().map(String::as_str).unwrap_or("");
        for (name, step) in STEPS {
            if !filter.is_empty() && !name.contains(filter) {
                continue;
            }
            eprintln!("==> {name}");
            step(&ssh, &out).map_err(|error| {
                let _ = vm.screenshot(&out.join(format!("{name}-failure.png")));
                format!("{name}: {error}")
            })?;
        }
        Ok(())
    })();
    vm.stop(&ssh);
    result
}

type Step = fn(&Ssh, &Path) -> Result<(), String>;

/// What `windows-live` runs, in order; a filter picks by name.
const STEPS: &[(&str, Step)] =
    &[("stand", stand), ("layer1", layer1), ("layer3", layer3), ("phone", phone), ("hosts", hosts)];

/// Slice 1's check: GPUI's own example opens a window on WARP in molf's
/// desktop session, and xa11y-windows reads its tree through UIA — the
/// platform and the bridge before any code of ours (research/windows-stand).
fn stand(ssh: &Ssh, _out: &Path) -> Result<(), String> {
    ssh.check(&in_tree("cargo build --locked --manifest-path research\\windows-stand\\Cargo.toml --bins"))?;
    match desk(ssh, "M:\\target\\debug\\probe.exe", None)? {
        0 => Ok(()),
        code => Err(format!("the probe exited with {code}")),
    }
}

/// Layers 1 and 2 (TS1, TS2) over ssh: every test of the workspace but the
/// live ones. Session 0 is enough — nothing here shows a window.
fn layer1(ssh: &Ssh, _out: &Path) -> Result<(), String> {
    // xtask is the host's: it drives QEMU and the emulator, and has no
    // business building for Windows. Clippy runs here too: nothing on Linux
    // lints the Windows code (`cargo xwin` cannot build libghostty-vt, zig
    // finds no MSVC headers there).
    ssh.check(&in_tree("cargo clippy --locked --workspace --exclude xtask --all-targets -- -D warnings"))?;
    ssh.check(&in_tree("cargo test --locked --workspace --exclude live --exclude xtask"))
}

/// Layer 3 (slice 3): the application and the test binary built over ssh,
/// the scenarios run in molf's desktop session, one at a time — the
/// desktop and its keyboard are one for all of them.
fn layer3(ssh: &Ssh, _out: &Path) -> Result<(), String> {
    ssh.check(&in_tree(
        "cargo build --locked -p molf -p molf-server -p molf-hold -p molf-com && \
         cargo test --locked -p live --test live --no-run",
    ))?;
    let env = [("MOLF_APP_BIN", "M:\\target\\debug\\molf.exe")];
    match desk(ssh, "cargo test --locked -p live --test live -- --test-threads=1", Some(&env[..]))? {
        0 => Ok(()),
        code => Err(format!("the live tests exited with {code}")),
    }
}

/// `cargo xtask windows-package`: the release build of this tree in a fresh
/// VM, packed by `package.ps1`, tried by `package-smoke.ps1` and brought
/// back to `target/windows-package/molf-windows-x86_64.zip`. A release build of the
/// window compiles its shaders with `fxc.exe`, so it is made on Windows.
fn package(home: &Home) -> Result<(), String> {
    let out = workspace().join("target/windows-package");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let vm = up(home)?;
    let ssh = home.ssh();
    let result = (|| {
        sync(&ssh)?;
        ssh.check(&in_tree("cargo build --locked --release -p molf -p molf-server -p molf-hold -p molf-com"))?;
        ssh.check(&in_tree(
            "powershell -NoProfile -ExecutionPolicy Bypass -File crates\\xtask\\src\\windows\\package.ps1 \
             -Out C:\\stand\\molf-windows-x86_64.zip",
        ))?;
        // The zip as a person gets it, on the desktop: unpacked, `molf`
        // typed in cmd, the window, its daemon and molf's ConPTY found
        // beside the programs.
        let smoke = "powershell -NoProfile -ExecutionPolicy Bypass -File \
                     crates\\xtask\\src\\windows\\package-smoke.ps1 -Zip C:\\stand\\molf-windows-x86_64.zip";
        match desk(&ssh, smoke, None)? {
            0 => {}
            code => return Err(format!("the package smoke exited with {code}")),
        }
        let zip = out.join("molf-windows-x86_64.zip");
        ssh.get("C:/stand/molf-windows-x86_64.zip", &zip)?;
        eprintln!("{}", zip.display());
        Ok(())
    })();
    vm.stop(&ssh);
    result
}

/// The phone over the network (slice 8): the stand's daemon listens on its
/// network card, and a phone's core on this host pairs with it through the
/// port QEMU forwards — through Windows' own firewall. Refused first, as a
/// first start is until the person answers the firewall's question; let in
/// once the rule that answer makes is there.
fn phone(ssh: &Ssh, _out: &Path) -> Result<(), String> {
    ssh.check(&in_tree("cargo build --locked -q -p molf -p molf-server -p molf-hold -p molf-com"))?;
    // Copied, not written over ssh: a JSON's quotes do not survive cmd and
    // PowerShell in one line.
    let config = std::env::temp_dir().join(format!("molf-phone-daemon-{}.json", std::process::id()));
    std::fs::write(&config, r#"{ "net": { "enabled": true, "listen": ["Ethernet:7337"] }, "tray": false }"#)
        .map_err(|e| e.to_string())?;
    ssh.check("if not exist C:\\phone\\config mkdir C:\\phone\\config")?;
    let put = ssh.put(&config, "C:/phone/config/daemon.json");
    let _ = std::fs::remove_file(&config);
    put?;
    let pair_once = |expect_refused: bool| -> Result<(), String> {
        let _ = ssh.output("del C:\\phone\\pair.txt 2>nul");
        let pairing = ssh.clone();
        let waiting = std::thread::spawn(move || {
            pairing.output(&in_tree(
                "M:\\target\\debug\\molf-com.exe --config-dir C:\\phone\\config --state-dir C:\\phone\\state \
                 --runtime-dir C:\\phone\\run --pair > C:\\phone\\pair.txt 2>&1",
            ))
        });
        let deadline = Instant::now() + Duration::from_secs(60);
        let link = loop {
            let out = ssh.output("type C:\\phone\\pair.txt 2>nul")?;
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            if let Some(line) = text.lines().find(|line| line.starts_with("molf://pair?")) {
                break line.to_string();
            }
            if Instant::now() > deadline {
                return Err(format!("no pairing link from the stand:\n{text}"));
            }
            std::thread::sleep(Duration::from_secs(1));
        };
        // The address the stand wrote is its own network's; this host
        // reaches it through the forward. The fingerprint pins the rest.
        let forwarded = forward(&link, &format!("127.0.0.1:{}", vm::PHONE_PORT));
        let mut test = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        test.current_dir(workspace())
            .args(["test", "-q", "-p", "molf-mobile", "--test", "core", "--", "--ignored", "--exact"])
            .arg("a_phone_pairs_with_a_daemon_on_another_machine")
            .env("MOLF_TEST_PAIR_LINK", &forwarded)
            .env("MOLF_TEST_EXPECT_REFUSED", if expect_refused { "1" } else { "0" });
        let passed = test.status().map_err(|e| e.to_string())?.success();
        if expect_refused {
            // Nobody paired: the stand's `--pair` waits for its expiry; it
            // is ended with its daemon below.
            let _ = ssh.output("taskkill /f /im molf-server.exe /im molf.exe /im molf-com.exe /im molf-hold.exe");
        }
        let _ = waiting.join();
        if passed { Ok(()) } else { Err(format!("the phone's check failed (refused expected: {expect_refused})")) }
    };
    let _ = ssh.output("netsh advfirewall firewall delete rule name=molf-server");
    pair_once(true)?;
    ssh.check(
        "netsh advfirewall firewall add rule name=molf-server dir=in action=allow \
         program=M:\\target\\debug\\molf-server.exe enable=yes profile=any",
    )?;
    let paired = pair_once(false);
    // The paired daemon would outlive the step and hold molf-server.exe,
    // which the next step's build replaces.
    let _ = ssh.output(&in_tree(
        "M:\\target\\debug\\molf-com.exe --config-dir C:\\phone\\config --state-dir C:\\phone\\state \
         --runtime-dir C:\\phone\\run --stop",
    ));
    let _ = ssh.output("netsh advfirewall firewall delete rule name=molf-server");
    paired
}

/// `link` with every `addr=` replaced by `addr`.
fn forward(link: &str, addr: &str) -> String {
    let (head, query) = link.split_once('?').unwrap_or((link, ""));
    let mut parts: Vec<String> = query.split('&').filter(|part| !part.starts_with("addr=")).map(String::from).collect();
    parts.insert(0, format!("addr={addr}"));
    format!("{head}?{}", parts.join("&"))
}

/// Another host over `ssh` (slice 9): the stand's window, through the
/// system's Win32-OpenSSH, reaches an `sshd` of this host's live layer
/// (`stand_far.rs`), whose `molf-server proxy` starts a daemon there; a
/// session of it shows in the window, and what the window types in it is
/// read here. The far server is built as `unknown`, the build the stand's
/// tree — copied without `.git` — calls itself (D204).
fn hosts(ssh: &Ssh, out: &Path) -> Result<(), String> {
    let workspace = workspace();
    let far_target = workspace.join("target/windows-hosts");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    vm::run(
        Command::new(&cargo)
            .current_dir(&workspace)
            .args(["build", "-q", "-p", "molf-server"])
            .env("MOLF_BUILD_ID", "unknown")
            .env("CARGO_TARGET_DIR", &far_target),
    )?;
    let far_files = out.join("hosts");
    let _ = std::fs::remove_dir_all(&far_files);
    let mark = format!("{}", std::process::id());
    let (name, typed) = (format!("far-{mark}"), format!("typed-{mark}"));
    let mut far = Command::new(&cargo)
        .current_dir(&workspace)
        .args(["test", "-q", "-p", "live", "--test", "live", "--", "--ignored", "--exact"])
        .arg("stand_far::far_side_for_the_windows_stand")
        .env("MOLF_FAR_OUT", &far_files)
        .env("MOLF_FAR_SERVER", far_target.join("debug/molf-server"))
        .env("MOLF_FAR_NAME", &name)
        .env("MOLF_FAR_TYPED", &typed)
        .spawn()
        .map_err(|e| format!("the far side did not start: {e}"))?;
    let result = (|| {
        let deadline = Instant::now() + Duration::from_secs(900);
        while !far_files.join("ready").exists() {
            if let Ok(Some(status)) = far.try_wait() {
                return Err(format!("the far side ended before it was ready: {status}"));
            }
            if Instant::now() > deadline {
                return Err("the far side was never ready".into());
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        ssh.check("if not exist C:\\Users\\molf\\.ssh mkdir C:\\Users\\molf\\.ssh")?;
        ssh.put(&far_files.join("id"), "C:/Users/molf/.ssh/molftest_id")?;
        ssh.put(&far_files.join("id-locked"), "C:/Users/molf/.ssh/molftest_locked")?;
        ssh.put(&far_files.join("config"), "C:/Users/molf/.ssh/config")?;
        ssh.check(&in_tree(
            "cargo build --locked -q -p molf -p molf-server -p molf-hold -p molf-com && \
             cargo test --locked -q -p live --test live --no-run",
        ))?;
        // First the host behind a passphrase: the plain one ends the far
        // side once the typed line is there.
        let locked = [
            ("MOLF_APP_BIN", "M:\\target\\debug\\molf.exe"),
            ("MOLF_TEST_HOST", "molftest-locked"),
            ("MOLF_TEST_FAR_NAME", name.as_str()),
            ("MOLF_TEST_PASSPHRASE", "open-sesame"),
        ];
        let plain = [
            ("MOLF_APP_BIN", "M:\\target\\debug\\molf.exe"),
            ("MOLF_TEST_HOST", "molftest"),
            ("MOLF_TEST_FAR_NAME", name.as_str()),
            ("MOLF_TEST_FAR_TYPED", typed.as_str()),
        ];
        for (test, env) in [("a_host_behind_a_passphrase", &locked[..]), ("a_host_over_ssh", &plain[..])] {
            let run = format!("cargo test --locked -p live --test live -- --ignored --exact windows::{test}");
            match desk(ssh, &run, Some(env))? {
                0 => {}
                code => return Err(format!("windows::{test} on the stand exited with {code}")),
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = far.kill();
    }
    let far_status = far.wait().map_err(|e| e.to_string())?;
    result?;
    if far_status.success() { Ok(()) } else { Err(format!("the far side failed: {far_status}")) }
}
