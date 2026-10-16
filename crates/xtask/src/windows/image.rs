//! `cargo xtask windows-image`: the stand's base image, from Microsoft's
//! evaluation ISO to a Windows 11 with ssh, the MSVC tools, rustup and Zig.
//! Each stage leaves a mark in the home directory, so a run that failed
//! half-way continues from the stage that failed; `--rebuild` starts over.

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use super::vm::{self, Disks, Home, Vm};

/// The evaluation of Windows 11 Enterprise, current release (decided by the
/// owner, plan/windows.md). Microsoft publishes no hash: the file is pinned
/// by the first download (`iso/win11.txt`), and a different file behind the
/// same link is a reason to rebuild the image, not an error.
const ISO_LINK: &str = "https://go.microsoft.com/fwlink/?LinkId=2382600&clcid=0x409&culture=en-us&country=us";

/// What the image carries besides Windows, pinned by hash. rustup-init and
/// the Build Tools bootstrapper have no fixed release to pin: rustup's hash
/// is checked against the one published beside it, and the bootstrapper
/// fetches its own packages anyway.
struct Download {
    file: &'static str,
    url: &'static str,
    sha256: Option<&'static str>,
}

const DOWNLOADS: &[Download] = &[
    Download {
        file: "OpenSSH-Win64.msi",
        url: "https://github.com/PowerShell/Win32-OpenSSH/releases/download/10.0.0.0p2-Preview/OpenSSH-Win64-v10.0.0.0.msi",
        sha256: Some("ddec9c53864280759cf9f74791cefd387100e3946aa849a1c138a4ed1b96b7d9"),
    },
    Download {
        file: "Git-64-bit.exe",
        url: "https://github.com/git-for-windows/git/releases/download/v2.56.0.windows.2/Git-2.56.0.2-64-bit.exe",
        sha256: Some("52188f917b378f00c70ec136bcf090005f30d44fbc4eba0bce759cc6592d60f6"),
    },
    Download {
        file: "PowerShell-win-x64.msi",
        url: "https://github.com/PowerShell/PowerShell/releases/download/v7.6.7/PowerShell-7.6.7-win-x64.msi",
        sha256: Some("ec575cef9ec56fcd905de0d5eeac9cb7f81a0a65abb87bb5cd0e87fdfe2b8cc0"),
    },
    // Ghostty's minimum_zig_version (vendor/ghostty/build.zig.zon), the
    // same Zig the dev shell has.
    Download {
        file: "zig.zip",
        url: "https://ziglang.org/download/0.16.0/zig-x86_64-windows-0.16.0.zip",
        sha256: Some("68659eb5f1e4eb1437a722f1dd889c5a322c9954607f5edcf337bc3684a75a7e"),
    },
    Download {
        file: "rustup-init.exe",
        url: "https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe",
        sha256: None,
    },
    Download { file: "vs_BuildTools.exe", url: "https://aka.ms/vs/17/release/vs_BuildTools.exe", sha256: None },
];

const AUTOUNATTEND: &str = include_str!("autounattend.xml");
const SETUP: &str = include_str!("setup.ps1");

/// The stand's own scripts, put into C:\stand of the image.
pub fn scripts() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/windows")
}

pub fn run(home: &Home, args: &[String]) -> Result<(), String> {
    let rebuild = args.iter().any(|arg| arg == "--rebuild");
    if rebuild {
        for stale in ["base.qcow2", "base.vars.fd", "base.installed", "base.done"] {
            let _ = std::fs::remove_file(home.path(stale));
        }
    }
    if home.path("base.done").exists() {
        eprintln!("==> the image is ready ({}); `--rebuild` makes a new one", home.path("base.qcow2").display());
        return Ok(());
    }
    home.ensure_key()?;
    let iso = iso(home)?;
    let downloads = home.path("downloads");
    std::fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
    for download in DOWNLOADS {
        fetch(download, &downloads)?;
    }

    if !home.path("base.installed").exists() {
        install(home, &iso, &downloads)?;
        std::fs::write(home.path("base.installed"), "").map_err(|e| e.to_string())?;
    }
    provision(home, &downloads)?;
    std::fs::write(home.path("base.done"), sha256(&iso)?).map_err(|e| e.to_string())?;
    eprintln!("==> the image is ready: {}", home.path("base.qcow2").display());
    Ok(())
}

/// The ISO, downloaded once and pinned by its hash.
fn iso(home: &Home) -> Result<PathBuf, String> {
    let dir = home.path("iso");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let iso = dir.join("win11.iso");
    let pin = dir.join("win11.txt");
    if !iso.exists() {
        eprintln!("==> downloading the Windows 11 evaluation (about 8 GB)");
        let part = dir.join("win11.iso.part");
        vm::run(Command::new("curl").args(["-fL", "--retry", "3", "-C", "-", "-o"]).arg(&part).arg(ISO_LINK))?;
        std::fs::rename(&part, &iso).map_err(|e| e.to_string())?;
    }
    let hash = sha256(&iso)?;
    match std::fs::read_to_string(&pin) {
        Ok(text) if !text.contains(&hash) => {
            return Err(format!(
                "{} is not the ISO pinned in {}: Microsoft changed the file behind the link; \
                 delete the pin and run with --rebuild",
                iso.display(),
                pin.display()
            ));
        }
        Ok(_) => {}
        Err(_) => std::fs::write(&pin, format!("link {ISO_LINK}\nsha256 {hash}\n")).map_err(|e| e.to_string())?,
    }
    Ok(iso)
}

fn fetch(download: &Download, dir: &Path) -> Result<(), String> {
    let to = dir.join(download.file);
    if !to.exists() {
        eprintln!("==> downloading {}", download.file);
        let part = dir.join(format!("{}.part", download.file));
        vm::run(Command::new("curl").args(["-fsSL", "--retry", "3", "-o"]).arg(&part).arg(download.url))?;
        std::fs::rename(&part, &to).map_err(|e| e.to_string())?;
    }
    let expected = match download.sha256 {
        Some(hash) => hash.to_owned(),
        None if download.file == "rustup-init.exe" => {
            let out = Command::new("curl")
                .args(["-fsSL", &format!("{}.sha256", download.url)])
                .output()
                .map_err(|e| e.to_string())?;
            String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap_or_default().to_owned()
        }
        None => return Ok(()),
    };
    let actual = sha256(&to)?;
    if actual != expected {
        let _ = std::fs::remove_file(&to);
        return Err(format!("{}: sha256 {actual}, expected {expected}; deleted, run again", download.file));
    }
    Ok(())
}

pub fn sha256(file: &Path) -> Result<String, String> {
    let out = Command::new("sha256sum").arg(file).output().map_err(|e| format!("sha256sum: {e}"))?;
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .map(str::to_owned)
        .ok_or_else(|| format!("sha256sum {}: no output", file.display()))
}

/// Windows Setup from the ISO with the answers beside it, up to the first
/// logon that opens ssh.
fn install(home: &Home, iso: &Path, downloads: &Path) -> Result<(), String> {
    let answers_dir = home.path("answers");
    let _ = std::fs::remove_dir_all(&answers_dir);
    std::fs::create_dir_all(&answers_dir).map_err(|e| e.to_string())?;
    std::fs::write(answers_dir.join("autounattend.xml"), AUTOUNATTEND).map_err(|e| e.to_string())?;
    std::fs::write(answers_dir.join("setup.ps1"), SETUP).map_err(|e| e.to_string())?;
    std::fs::copy(downloads.join("OpenSSH-Win64.msi"), answers_dir.join("OpenSSH-Win64.msi"))
        .map_err(|e| e.to_string())?;
    std::fs::copy(home.key().with_extension("pub"), answers_dir.join("authorized_keys")).map_err(|e| e.to_string())?;
    let answers = home.path("answers.iso");
    vm::run(
        Command::new("xorriso")
            .args(["-as", "mkisofs", "-quiet", "-J", "-r", "-V", "MOLF_ANSWERS", "-o"])
            .arg(&answers)
            .arg(&answers_dir),
    )?;

    let base = home.path("base.qcow2");
    let vars = home.path("base.vars.fd");
    let _ = std::fs::remove_file(&base);
    vm::run(Command::new("qemu-img").args(["create", "-q", "-f", "qcow2"]).arg(&base).arg("128G"))?;
    vm::fresh_vars(&vars)?;

    eprintln!("==> installing Windows (20–40 minutes; the screen is in {})", home.path("install.png").display());
    let vm = Vm::start(
        home,
        &Disks { system: &base, vars: &vars, cache: None, install: Some((iso, &answers)), unsafe_cache: false },
    )?;
    answer_boot_prompt(&vm, home)?;
    let ssh = home.ssh();
    let shot = home.path("install.png");
    let mut last_shot = Duration::ZERO;
    let waited = ssh.wait(Duration::from_secs(90 * 60), |elapsed| {
        if elapsed - last_shot > Duration::from_secs(30) {
            let _ = vm.screenshot(&shot);
            last_shot = elapsed;
        }
    });
    if let Err(error) = waited {
        let _ = vm.screenshot(&shot);
        vm.kill();
        return Err(format!("{error}; the last screen is {}", shot.display()));
    }
    // sshd answers before setup.ps1 has finished the rest.
    let start = Instant::now();
    while !ssh.output("type C:\\stand\\setup-done.txt").is_ok_and(|out| out.status.success()) {
        if start.elapsed() > Duration::from_secs(600) {
            vm.kill();
            return Err("setup.ps1 did not finish; C:\\Windows\\Temp\\molf-setup*.log in the VM".into());
        }
        std::thread::sleep(Duration::from_secs(5));
    }
    eprintln!("==> Windows is installed; shutting down");
    vm.stop(&ssh);
    Ok(())
}

/// "Press any key to boot from CD or DVD": the ISO's UEFI loader asks, and
/// falls through to the empty disk when nobody answers. A key is pressed only
/// while the screen shows that line — keys sent blindly for a while reach
/// Setup instead, whose one button is Cancel (it happened on the first try).
fn answer_boot_prompt(vm: &Vm, home: &Home) -> Result<(), String> {
    let frame = home.path("boot.ppm");
    let start = Instant::now();
    let mut answered = false;
    loop {
        let prompt = vm.screen(&frame).is_ok_and(|screen| screen.shows_boot_prompt());
        if prompt {
            vm.send_key("ret")?;
            answered = true;
        } else if answered {
            let _ = std::fs::remove_file(&frame);
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(90) {
            let _ = vm.screenshot(&home.path("install.png"));
            vm.kill();
            return Err(format!(
                "the CD's boot prompt never showed; the screen is {}",
                home.path("install.png").display()
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Over ssh: the cache disk, the installers, and provision.ps1.
fn provision(home: &Home, downloads: &Path) -> Result<(), String> {
    let base = home.path("base.qcow2");
    let vars = home.path("base.vars.fd");
    let cache = ensure_cache(home)?;
    eprintln!("==> provisioning the image");
    let vm = Vm::start(
        home,
        &Disks { system: &base, vars: &vars, cache: Some(&cache), install: None, unsafe_cache: false },
    )?;
    let ssh = home.ssh();
    let result = (|| {
        ssh.wait(Duration::from_secs(600), |_| {})?;
        ssh.check("if not exist C:\\stand\\downloads mkdir C:\\stand\\downloads")?;
        for script in ["bridge.ps1", "env.cmd", "cache.ps1", "provision.ps1"] {
            ssh.put(&scripts().join(script), &format!("C:/stand/{script}"))?;
        }
        ssh.check("powershell -NoProfile -ExecutionPolicy Bypass -File C:\\stand\\cache.ps1")?;
        for download in DOWNLOADS {
            eprintln!("    copying {}", download.file);
            ssh.put(&downloads.join(download.file), &format!("C:/stand/downloads/{}", download.file))?;
        }
        ssh.check("powershell -NoProfile -ExecutionPolicy Bypass -File C:\\stand\\provision.ps1")?;
        // The installers are not needed again; a smaller base is a faster
        // overlay. Not a failure if something still holds one.
        let _ = ssh.output("rmdir /s /q C:\\stand\\downloads");
        Ok(())
    })();
    if let Err(error) = result {
        let _ = vm.screenshot(&home.path("provision.png"));
        vm.stop(&ssh);
        return Err(error);
    }
    vm.stop(&ssh);
    Ok(())
}

/// The cache disk, made empty when missing; the VM formats it (cache.ps1).
pub fn ensure_cache(home: &Home) -> Result<PathBuf, String> {
    let cache = home.path("cache.qcow2");
    if !cache.exists() {
        vm::run(Command::new("qemu-img").args(["create", "-q", "-f", "qcow2"]).arg(&cache).arg("256G"))?;
    }
    Ok(cache)
}
