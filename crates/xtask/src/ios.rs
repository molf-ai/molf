use std::{
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

use molf_proto::PairingClosedReason;

use crate::mobile::{
    daemon::{Daemon, Desk},
    target_dir,
};

const PHONE: &str = "iPhone 17";

pub fn run(args: &[String]) -> ExitCode {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = target_dir(&workspace).join("ios-live");
    if let Err(error) = std::fs::create_dir_all(&out) {
        eprintln!("cargo xtask ios-live: cannot create {}: {error}", out.display());
        return ExitCode::FAILURE;
    }
    let scenarios: Vec<&str> =
        if args.is_empty() { vec!["home", "terminal", "copy"] } else { args.iter().map(String::as_str).collect() };

    eprintln!("==> building the app and its UI tests");
    let built = Command::new(workspace.join("ios/build.sh")).arg("for-testing").status();
    if !built.is_ok_and(|status| status.success()) {
        eprintln!("cargo xtask ios-live: the app did not build");
        return ExitCode::FAILURE;
    }
    let phone = Phone { workspace: &workspace, out: &out };
    for scenario in scenarios {
        eprintln!("==> scenario {scenario}");
        let result = match scenario {
            "home" => home(&phone),
            "terminal" => terminal(&phone),
            "copy" => copy(&phone),
            other => Err(format!("unknown scenario {other}")),
        };
        if let Err(error) = result {
            eprintln!("cargo xtask ios-live: {scenario}: {error}");
            return ExitCode::FAILURE;
        }
    }
    eprintln!("==> screenshots in {}", out.display());
    ExitCode::SUCCESS
}

struct Phone<'a> {
    workspace: &'a Path,
    out: &'a Path,
}

impl Phone<'_> {
    fn daemon(&self) -> Result<Daemon, String> {
        Daemon::start(self.workspace, self.out)
    }

    fn forget_everything(&self) {
        let _ = simctl(&["uninstall", PHONE, "su.molf.ios"]);
        let _ = simctl(&["keychain", PHONE, "reset"]);
    }

    fn test(&self, name: &str, env: &[(&str, &str)]) -> Result<(), String> {
        let shots = self.out.join(name);
        let _ = std::fs::remove_dir_all(&shots);
        std::fs::create_dir_all(&shots).map_err(|e| e.to_string())?;
        let result = self.out.join(format!("{name}.xcresult"));
        let _ = std::fs::remove_dir_all(&result);
        let mut command = Command::new("xcodebuild");
        command
            .current_dir(self.workspace)
            .args(["test-without-building", "-quiet", "-project", "ios/molf-ios.xcodeproj", "-scheme", "molf-ios"])
            .args(["-destination", &format!("platform=iOS Simulator,name={PHONE}")])
            .args(["-derivedDataPath", "ios/build/derived", "-resultBundlePath"])
            .arg(&result)
            .arg(format!("-only-testing:molf-iosUITests/LiveTests/{name}"))
            .env("TEST_RUNNER_MOLF_SHOTS", &shots);
        for (key, value) in env {
            command.env(format!("TEST_RUNNER_{key}"), value);
        }
        let passed = command.status().map_err(|e| format!("xcodebuild: {e}"))?.success();
        if passed { Ok(()) } else { Err(format!("the UI test failed; its record is {}", result.display())) }
    }
}

fn simctl(args: &[&str]) -> Result<(), String> {
    let status = Command::new("xcrun")
        .arg("simctl")
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(format!("simctl {} failed", args.join(" "))) }
}

fn pair(daemon: &Daemon) -> Result<(Desk, String), String> {
    let desk = daemon.connect()?;
    desk.subscribe()?;
    let link = desk.open_pairing()?;
    Ok((desk, link))
}

fn home(phone: &Phone) -> Result<(), String> {
    phone.forget_everything();
    let daemon = phone.daemon()?;
    let (desk, link) = pair(&daemon)?;
    let folder = daemon.folder();
    desk.spawn(&folder, Some("alpha"))?;
    desk.spawn(&folder, Some("beta"))?;
    phone.test("testHome", &[("MOLF_LINK", &link), ("MOLF_SESSION", "beta")])?;
    desk.wait_for_pairing(PairingClosedReason::Paired)?;
    if desk.devices()? != 1 {
        return Err("one pairing, one device expected".into());
    }
    desk.close();
    daemon.stop()
}

fn terminal(phone: &Phone) -> Result<(), String> {
    phone.forget_everything();
    let daemon = phone.daemon()?;
    let (desk, link) = pair(&daemon)?;
    let work = desk.spawn(&daemon.folder(), Some("work"))?;
    desk.attach(&work)?;
    phone.test("testTerminal", &[("MOLF_LINK", &link), ("MOLF_SESSION", "work")])?;
    let (cols, rows) = desk.size_of(&work)?;
    if (cols, rows) == (80, 24) || !(30..=60).contains(&cols) {
        return Err(format!("the pty is {cols}×{rows}, not the phone's size"));
    }
    eprintln!("==> the phone typed last: the pty is {cols}×{rows}");
    desk.type_line(&work, "echo from-the-desk")?;
    desk.wait_for_size(&work, (80, 24))?;
    desk.close();
    daemon.stop()
}

fn copy(phone: &Phone) -> Result<(), String> {
    phone.forget_everything();
    let daemon = phone.daemon()?;
    let (desk, link) = pair(&daemon)?;
    desk.spawn(&daemon.folder(), Some("work"))?;
    phone.test("testCopy", &[("MOLF_LINK", &link), ("MOLF_SESSION", "work")])?;
    desk.close();
    daemon.stop()
}
