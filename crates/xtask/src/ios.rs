use std::{
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

use molf_proto::{PairingClosedReason, SessionInfo};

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
    let scenarios: Vec<&str> = if args.is_empty() {
        vec![
            "home",
            "terminal",
            "copy",
            "actions",
            "computers",
            "reorder",
            "pair",
            "voice",
            "notification",
            "light",
            "activity",
            "chat",
        ]
    } else {
        args.iter().map(String::as_str).collect()
    };

    eprintln!("==> building the app and its UI tests");
    let built = Command::new(workspace.join("apple/build.sh")).arg("for-testing").status();
    if !built.is_ok_and(|status| status.success()) {
        eprintln!("cargo xtask ios-live: the app did not build");
        return ExitCode::FAILURE;
    }
    let phone = Phone { workspace: &workspace, out: &out };
    let _ = simctl(&["boot", PHONE]);
    let appearance = simctl_output(&["ui", PHONE, "appearance"]).unwrap_or_else(|_| "light".into());
    let outcome = run_scenarios(&phone, &scenarios);
    let _ = simctl(&["ui", PHONE, "appearance", appearance.trim()]);
    if outcome.is_err() {
        return ExitCode::FAILURE;
    }
    eprintln!("==> screenshots in {}", out.display());
    ExitCode::SUCCESS
}

fn run_scenarios(phone: &Phone, scenarios: &[&str]) -> Result<(), ()> {
    for &scenario in scenarios {
        let _ = simctl(&["ui", PHONE, "appearance", "dark"]);
        eprintln!("==> scenario {scenario}");
        let result = match scenario {
            "home" => home(phone),
            "terminal" => terminal(phone),
            "copy" => copy(phone),
            "actions" => actions(phone),
            "computers" => computers(phone),
            "reorder" => reorder(phone),
            "pair" => pairing(phone),
            "voice" => voice(phone),
            "notification" => notification(phone),
            "light" => light(phone),
            "activity" => activity(phone),
            "chat" => chat(phone),
            other => Err(format!("unknown scenario {other}")),
        };
        if let Err(error) = result {
            eprintln!("cargo xtask ios-live: {scenario}: {error}");
            return Err(());
        }
    }
    Ok(())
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
        self.test_while(name, env, |_| Ok(()))
    }

    fn test_while(
        &self,
        name: &str,
        env: &[(&str, &str)],
        during: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let shots = self.out.join(name);
        let _ = std::fs::remove_dir_all(&shots);
        std::fs::create_dir_all(&shots).map_err(|e| e.to_string())?;
        let result = self.out.join(format!("{name}.xcresult"));
        let _ = std::fs::remove_dir_all(&result);
        let mut command = Command::new("xcodebuild");
        command
            .current_dir(self.workspace)
            .args(["test-without-building", "-quiet", "-collect-test-diagnostics", "never"])
            .args(["-project", "apple/molf.xcodeproj", "-scheme", "molf-ios"])
            .args(["-destination", &format!("platform=iOS Simulator,name={PHONE}")])
            .args(["-derivedDataPath", "apple/build/derived", "-resultBundlePath"])
            .arg(&result)
            .arg(format!("-only-testing:molf-iosUITests/LiveTests/{name}"))
            .env("TEST_RUNNER_MOLF_SHOTS", &shots);
        for (key, value) in env {
            command.env(format!("TEST_RUNNER_{key}"), value);
        }
        let mut child = command.spawn().map_err(|e| format!("xcodebuild: {e}"))?;
        let meanwhile = during(&shots);
        let passed = child.wait().map_err(|e| format!("xcodebuild: {e}"))?.success();
        meanwhile?;
        if passed { Ok(()) } else { Err(format!("the UI test failed; its record is {}", result.display())) }
    }
}

fn wait_for_file(path: &Path) -> Result<(), String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    while std::time::Instant::now() < deadline {
        if path.exists() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err(format!("the UI test never wrote {}", path.display()))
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

fn simctl_output(args: &[&str]) -> Result<String, String> {
    let output = Command::new("xcrun").arg("simctl").args(args).output().map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!("simctl {} failed", args.join(" ")))
    }
}

fn pair(daemon: &Daemon) -> Result<(Desk, String), String> {
    let desk = daemon.connect()?;
    desk.subscribe()?;
    let link = desk.open_pairing()?;
    Ok((desk, link))
}

fn with_daemon(
    phone: &Phone,
    daemon: Result<Daemon, String>,
    scenario: impl FnOnce(&Daemon, &Desk, &str) -> Result<(), String>,
) -> Result<(), String> {
    phone.forget_everything();
    let daemon = daemon?;
    let result = pair(&daemon).and_then(|(desk, link)| {
        let result = scenario(&daemon, &desk, &link);
        desk.close();
        result
    });
    let _ = daemon.stop();
    result
}

fn home(phone: &Phone) -> Result<(), String> {
    with_daemon(phone, phone.daemon(), |daemon, desk, link| {
        let folder = daemon.folder();
        desk.spawn(&folder, Some("alpha"))?;
        desk.spawn(&folder, Some("beta"))?;
        phone.test("testHome", &[("MOLF_LINK", link), ("MOLF_SESSION", "beta")])?;
        desk.wait_for_pairing(PairingClosedReason::Paired)?;
        if desk.devices()? != 1 {
            return Err("one pairing, one device expected".into());
        }
        Ok(())
    })
}

fn terminal(phone: &Phone) -> Result<(), String> {
    with_daemon(phone, phone.daemon(), |daemon, desk, link| {
        let work = desk.spawn(&daemon.folder(), Some("work"))?;
        desk.attach(&work)?;
        phone.test("testTerminal", &[("MOLF_LINK", link), ("MOLF_SESSION", "work")])?;
        let (cols, rows) = desk.size_of(&work)?;
        if (cols, rows) == (80, 24) || !(30..=60).contains(&cols) {
            return Err(format!("the pty is {cols}×{rows}, not the phone's size"));
        }
        eprintln!("==> the phone typed last: the pty is {cols}×{rows}");
        desk.type_line(&work, "echo from-the-desk")?;
        desk.wait_for_size(&work, (80, 24)).map(drop)
    })
}

fn copy(phone: &Phone) -> Result<(), String> {
    with_daemon(phone, phone.daemon(), |daemon, desk, link| {
        desk.spawn(&daemon.folder(), Some("work"))?;
        phone.test("testCopy", &[("MOLF_LINK", link), ("MOLF_SESSION", "work")])
    })
}

fn with_agent(phone: &Phone) -> Result<(Daemon, PathBuf), String> {
    let fake_bin = phone.workspace.join("crates/live/fixtures/fake-bin");
    let path = format!("{}:{}", fake_bin.display(), std::env::var("PATH").unwrap_or_default());
    let gates = phone.out.join(format!("gates-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&gates);
    std::fs::create_dir_all(&gates).map_err(|e| e.to_string())?;
    let env = vec![("PATH".to_string(), path), ("FAKE_AGENT_GATE".to_string(), gates.to_string_lossy().into_owned())];
    Ok((Daemon::start_with(phone.workspace, phone.out, env)?, gates))
}

fn start_agent(daemon: &Daemon, desk: &Desk) -> Result<SessionInfo, String> {
    let agent = desk.spawn_program(&daemon.folder(), None, Some("/bin/sh"))?;
    desk.type_line(&agent, "claude")?;
    desk.wait_for_sessions("the agent at work", |list| list.iter().any(|s| s.agent.is_some()))?;
    Ok(agent)
}

fn actions(phone: &Phone) -> Result<(), String> {
    let daemon = with_agent(phone).map(|(daemon, _)| daemon);
    with_daemon(phone, daemon, |daemon, desk, link| {
        let plain = desk.spawn(&daemon.folder(), None)?;
        start_agent(daemon, desk)?;
        phone.test("testActions", &[("MOLF_LINK", link), ("MOLF_SESSION", &plain.name)])?;
        let home =
            std::fs::canonicalize(std::env::var("HOME").map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let left = desk.sessions()?;
        if left.len() != 1 || left[0].cwd.as_path() != home || left[0].pinned || left[0].user_name.is_some() {
            return Err(format!(
                "left behind: {:?}",
                left.iter().map(|s| (&s.name, s.pinned, &s.cwd)).collect::<Vec<_>>()
            ));
        }
        phone.test_while("testUnreachable", &[("MOLF_SESSION", &left[0].name)], |shots| {
            wait_for_file(&shots.join("connected"))?;
            daemon.stop()
        })
    })
}

fn named(link: &str, name: &str) -> String {
    match link.split_once("&name=") {
        Some((head, _)) => format!("{head}&name={name}"),
        None => format!("{link}&name={name}"),
    }
}

fn computers(phone: &Phone) -> Result<(), String> {
    let (laptop, gates) = with_agent(phone)?;
    let laptop_result = (|| {
        let (laptop_desk, laptop_link) = pair(&laptop)?;
        start_agent(&laptop, &laptop_desk)?;
        std::fs::write(gates.join("1"), "").map_err(|e| e.to_string())?;
        laptop_desk.wait_for_sessions("the agent waiting", |list| {
            list.iter().any(|s| s.agent.as_ref().is_some_and(|a| a.state == molf_proto::AgentState::Waiting))
        })?;
        with_daemon(phone, phone.daemon(), |workstation, desk, link| {
            desk.spawn(&workstation.folder(), Some("alpha"))?;
            let links = format!("{} {}", named(&laptop_link, "laptop"), named(link, "workstation"));
            phone.test("testComputers", &[("MOLF_LINK", &links)])?;
            if laptop_desk.devices()? != 1 {
                return Err("forgetting on the phone revoked the device on the computer".into());
            }
            Ok(())
        })
    })();
    let _ = laptop.stop();
    laptop_result
}

fn reorder(phone: &Phone) -> Result<(), String> {
    with_daemon(phone, phone.daemon(), |daemon, desk, link| {
        let folder = daemon.folder();
        for name in ["alpha", "beta", "gamma"] {
            desk.spawn(&folder, Some(name))?;
        }
        phone.test("testReorder", &[("MOLF_LINK", link)])?;
        let order = desk.sessions()?;
        let shown: Vec<_> = order.iter().map(|s| (s.name.as_str(), s.pinned)).collect();
        if shown.first() != Some(&("gamma", true)) || shown[1..].iter().any(|(_, pinned)| *pinned) {
            return Err(format!("the daemon's order is {shown:?}"));
        }
        Ok(())
    })
}

fn with_param(link: &str, key: &str, value: &str) -> String {
    let (head, query) = link.split_once('?').unwrap_or((link, ""));
    let query: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((k, _)) if k == key => format!("{k}={value}"),
            _ => pair.to_string(),
        })
        .collect();
    format!("{head}?{}", query.join("&"))
}

fn pairing(phone: &Phone) -> Result<(), String> {
    let other = phone.daemon()?;
    let result = pair(&other).and_then(|(other_desk, other_link)| {
        let refused = with_param(&other_link, "secret", &"0".repeat(32));
        let result = with_daemon(phone, phone.daemon(), |daemon, desk, link| {
            desk.spawn(&daemon.folder(), Some("alpha"))?;
            let closed =
                std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?;
            let unreachable = with_param(link, "addr", &closed.to_string());
            phone.test(
                "testPair",
                &[
                    ("MOLF_NOT_A_LINK", "nonsense"),
                    ("MOLF_REFUSED", &refused),
                    ("MOLF_UNREACHABLE", &unreachable),
                    ("MOLF_VALID", link),
                    ("MOLF_SESSION", "alpha"),
                ],
            )?;
            desk.wait_for_pairing(PairingClosedReason::Paired)?;
            if desk.devices()? != 1 {
                return Err("one pairing, one device expected".into());
            }
            Ok(())
        });
        other_desk.close();
        result
    });
    let _ = other.stop();
    result
}

fn voice(phone: &Phone) -> Result<(), String> {
    with_daemon(phone, phone.daemon(), |daemon, desk, link| {
        daemon.set_voice(true)?;
        desk.spawn(&daemon.folder(), Some("work"))?;
        let fixture = phone.workspace.join("crates/live/fixtures/birch-canoe.raw");
        let speech = if std::env::var_os("GEMINI_API_KEY").is_some() { "1" } else { "0" };
        if speech == "0" {
            eprintln!("==> no GEMINI_API_KEY: the phone is told to set one, and the phrase is not checked");
        }
        phone.test(
            "testVoice",
            &[
                ("MOLF_LINK", link),
                ("MOLF_SESSION", "work"),
                ("MOLF_DICTATION", &fixture.to_string_lossy()),
                ("MOLF_SPEECH", speech),
            ],
        )
    })
}

fn notification(phone: &Phone) -> Result<(), String> {
    let (daemon, gates) = with_agent(phone)?;
    with_daemon(phone, Ok(daemon), |daemon, desk, link| {
        desk.spawn(&daemon.folder(), Some("work"))?;
        start_agent(daemon, desk)?;
        phone.test_while("testNotification", &[("MOLF_LINK", link)], |shots| {
            wait_for_file(&shots.join("ready"))?;
            std::fs::write(gates.join("1"), "").map_err(|e| e.to_string())
        })
    })
}

fn light(phone: &Phone) -> Result<(), String> {
    let (daemon, gates) = with_agent(phone)?;
    with_daemon(phone, Ok(daemon), |daemon, desk, link| {
        start_agent(daemon, desk)?;
        std::fs::write(gates.join("1"), "").map_err(|e| e.to_string())?;
        desk.wait_for_sessions("the agent waiting", |list| {
            list.iter().any(|s| s.agent.as_ref().is_some_and(|a| a.state == molf_proto::AgentState::Waiting))
        })?;
        desk.spawn(&daemon.folder(), Some("work"))?;
        simctl(&["ui", PHONE, "appearance", "light"])?;
        phone.test("testLight", &[("MOLF_LINK", &named(link, "workstation"))])
    })
}

fn activity(phone: &Phone) -> Result<(), String> {
    let (daemon, gates) = with_agent(phone)?;
    with_daemon(phone, Ok(daemon), |daemon, desk, link| {
        let agent = start_agent(daemon, desk)?;
        std::fs::write(gates.join("1"), "").map_err(|e| e.to_string())?;
        desk.wait_for_sessions("the agent waiting", |list| {
            list.iter().any(|s| s.agent.as_ref().is_some_and(|a| a.state == molf_proto::AgentState::Waiting))
        })?;
        phone.test_while("testActivity", &[("MOLF_LINK", &named(link, "workstation"))], |shots| {
            wait_for_file(&shots.join("answered"))?;
            desk.wait_for_sessions("the agent answered from the Lock Screen", |list| {
                list.iter().any(|s| {
                    s.id == agent.id && s.agent.as_ref().is_some_and(|a| a.state == molf_proto::AgentState::Working)
                })
            })
            .map(drop)
        })
    })
}

fn chat(phone: &Phone) -> Result<(), String> {
    let fake_bin = phone.workspace.join("crates/live/fixtures/fake-chat-bin");
    let path = format!("{}:{}", fake_bin.display(), std::env::var("PATH").unwrap_or_default());
    let daemon = Daemon::start_with(phone.workspace, phone.out, vec![("PATH".to_string(), path)]);
    with_daemon(phone, daemon, |daemon, desk, link| {
        let agent = start_agent(daemon, desk)?;
        let name = "Flaky reconnect test";
        desk.wait_for_sessions("the agent reporting through the plugin, named by its title", |list| {
            list.iter().any(|s| s.id == agent.id && s.name == name && s.agent.as_ref().is_some_and(|a| a.chat))
        })?;
        phone.test("testChat", &[("MOLF_LINK", link), ("MOLF_SESSION", name)])
    })
}
