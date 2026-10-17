//! The pseudoconsole and a real program in every test, on Windows: what the
//! program received, what the engine made of what it printed, how the
//! session ends. `cmd.exe` stands in for the shell — it is on every Windows
//! and starts in milliseconds.

use super::*;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(15);

struct Probe {
    session: Session,
    events: mpsc::Receiver<Event>,
    seen: Vec<Event>,
}

fn cmd(script: &str) -> Launch {
    let mut launch = Launch::shell(std::env::temp_dir());
    launch.program = "cmd.exe".to_string();
    launch.args = vec!["/d".to_string(), "/c".to_string(), script.to_string()];
    launch
}

impl Probe {
    fn start(script: &str) -> Self {
        Self::spawn(cmd(script))
    }

    fn spawn(launch: Launch) -> Self {
        let (tx, events) = mpsc::channel();
        let listener: Listener = Arc::new(move |_, event| {
            let _ = tx.send(event);
        });
        let session = Session::spawn(PtyId(1), launch, listener).expect("spawn");
        Self { session, events, seen: Vec::new() }
    }

    fn screen(&self) -> String {
        self.session
            .frame()
            .rows
            .iter()
            .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn wait_text(&mut self, needle: &str) -> String {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let screen = self.screen();
            if screen.contains(needle) {
                return screen;
            }
            assert!(Instant::now() < deadline, "{needle:?} never appeared on:\n{screen}");
            self.pump(Duration::from_millis(20));
        }
    }

    fn pump(&mut self, wait: Duration) {
        if let Ok(event) = self.events.recv_timeout(wait) {
            self.seen.push(event);
        }
        self.seen.extend(self.events.try_iter());
    }

    fn wait_exit(&mut self) -> Exit {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(Event::Exited(exit)) = self.seen.iter().find(|event| matches!(event, Event::Exited(_))) {
                return *exit;
            }
            assert!(Instant::now() < deadline, "the session never ended; screen:\n{}", self.screen());
            self.pump(Duration::from_millis(20));
        }
    }
}

#[test]
fn output_reaches_the_screen_and_the_exit_code_comes_back_whole() {
    let mut probe = Probe::start("echo hello from cmd& exit /b 3");
    probe.wait_text("hello from cmd");
    assert_eq!(probe.wait_exit(), Exit::Code(3));
    assert!(!probe.session.is_alive());
}

/// All 32 bits: a code past 255 is what a crash looks like on Windows.
#[test]
fn a_large_exit_code_is_not_cut() {
    let mut probe = Probe::start("exit /b -1073741819");
    assert_eq!(probe.wait_exit(), Exit::Code(-1073741819));
}

#[test]
fn a_program_that_is_not_there_is_an_error_not_an_exit() {
    let mut launch = cmd("echo x");
    launch.program = "molf-no-such-program".to_string();
    let error = Session::spawn(PtyId(1), launch, Arc::new(|_, _| {})).err().expect("no program");
    assert_eq!(error.kind(), io::ErrorKind::NotFound);

    let mut launch = cmd("echo x");
    launch.cwd = std::env::temp_dir().join("molf-no-such-folder");
    assert!(Session::spawn(PtyId(1), launch, Arc::new(|_, _| {})).is_err(), "a folder that is not there");
}

#[test]
fn the_session_has_its_environment() {
    let mut launch = cmd("echo [%MOLF_SESSION%] [%TERM%] [%MOLF_PROBE%] [%MOLF_GONE%]");
    launch.env = vec![("MOLF_PROBE".into(), "probe value".into())];
    // Unset by the launch even when the registry has it.
    launch.unset = vec!["MOLF_GONE".into()];
    let mut probe = Probe::spawn(launch);
    probe.wait_text("[1] [xterm-256color] [probe value] [%MOLF_GONE%]");
}

/// What the person set with `setx` reaches the next session, without a
/// restart of the daemon (D266).
#[test]
fn a_variable_set_in_the_registry_reaches_the_next_session() {
    let name = format!("MOLF_REGISTRY_PROBE_{}", std::process::id());
    let set = {
        let _guard = crate::spawn_guard();
        std::process::Command::new("setx").args([&name, "from the registry"]).output().unwrap()
    };
    assert!(set.status.success());
    let mut probe = Probe::start(&format!("echo [%{name}%]"));
    let seen = probe.wait_text("[");
    {
        let _guard = crate::spawn_guard();
        let _ = std::process::Command::new("reg").args(["delete", "HKCU\\Environment", "/v", &name, "/f"]).output();
    }
    assert!(seen.contains("[from the registry]"), "{seen}");
}

#[test]
fn the_program_learns_the_size_and_a_resize() {
    let mut launch = cmd("mode con");
    launch.cols = 101;
    launch.rows = 33;
    let mut probe = Probe::spawn(launch);
    let screen = probe.wait_text("Columns:");
    assert!(screen.contains("101"), "{screen}");
    probe.wait_exit();

    let mut launch = cmd("ping -n 3 127.0.0.1 >nul & mode con");
    launch.cols = 80;
    let mut probe = Probe::spawn(launch);
    probe.session.resize(120, 40);
    let screen = probe.wait_text("Columns:");
    assert!(screen.contains("120"), "{screen}");
}

/// Typed input reaches an interactive program.
#[test]
fn input_reaches_the_program() {
    let mut launch = cmd("");
    launch.args = vec!["/d".into(), "/q".into(), "/k".into(), "prompt $G".into()];
    let mut probe = Probe::spawn(launch);
    probe.wait_text(">");
    probe.session.write(b"echo typed into molf\r").unwrap();
    probe.wait_text("typed into molf");
    probe.session.write(b"exit 7\r").unwrap();
    assert_eq!(probe.wait_exit(), Exit::Code(7));
}

/// What the program left attached to the console does not keep the session
/// going after the program's end (DM10).
#[test]
fn what_the_program_left_behind_does_not_keep_the_session() {
    let started = Instant::now();
    let mut probe = Probe::start("start /b ping -n 30 127.0.0.1 >nul & echo left one behind");
    probe.wait_text("left one behind");
    probe.wait_exit();
    assert!(started.elapsed() < Duration::from_secs(10), "the session waited for what was left behind");
}

/// A hang-up ends the program and what it runs.
#[test]
fn a_kill_ends_the_program() {
    let mut probe = Probe::start("echo up& ping -n 60 127.0.0.1 >nul& echo survived");
    probe.wait_text("up");
    let ping = {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(foreground) = probe.session.foreground().filter(|f| !f.leader) {
                break foreground;
            }
            assert!(Instant::now() < deadline, "cmd never started its ping");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    assert!(ping.comm.eq_ignore_ascii_case("ping"), "{ping:?}");
    probe.session.kill();
    let deadline = Instant::now() + Duration::from_secs(20);
    while molf_platform::windows::process_alive(ping.pid as u32) {
        if Instant::now() > deadline {
            let all = molf_platform::windows::process::snapshot();
            let me = std::process::id();
            let report: Vec<String> = all
                .iter()
                .filter(|e| {
                    e.parent == me
                        || e.pid == ping.pid as u32
                        || e.name.eq_ignore_ascii_case("cmd.exe")
                        || e.name.eq_ignore_ascii_case("openconsole.exe")
                })
                .map(|e| {
                    format!(
                        "{} {} parent {} cmd {:?}",
                        e.pid,
                        e.name,
                        e.parent,
                        molf_platform::windows::process::command_line(e.pid)
                    )
                })
                .collect();
            panic!("the ping outlived the hang-up; ping {}; {report:#?}", ping.pid);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    while probe.session.is_alive() {
        assert!(Instant::now() < deadline, "the session never noticed");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!probe.screen().contains("survived"));
}

/// The foreground is the shell's newest child, and the shell itself when it
/// runs nothing; the folder comes from the process.
#[test]
fn the_foreground_is_what_the_shell_runs() {
    let mut launch = cmd("");
    launch.args = vec!["/d".into(), "/q".into(), "/k".into(), "prompt $G".into()];
    let mut probe = Probe::spawn(launch);
    probe.wait_text(">");
    let idle = probe.session.foreground().expect("a foreground");
    assert!(idle.leader && idle.comm.eq_ignore_ascii_case("cmd"), "{idle:?}");
    let temp = molf_platform::system::canonical(std::env::temp_dir()).unwrap();
    assert_eq!(
        idle.cwd.as_deref().map(|cwd| cwd.to_string_lossy().to_lowercase()),
        Some(temp.to_string_lossy().to_lowercase())
    );
    probe.session.write(b"ping -n 30 127.0.0.1\r").unwrap();
    let deadline = Instant::now() + PATIENCE;
    let busy = loop {
        if let Some(foreground) = probe.session.foreground().filter(|f| !f.leader) {
            break foreground;
        }
        assert!(Instant::now() < deadline, "the ping never showed as the foreground");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(busy.comm.eq_ignore_ascii_case("ping"), "{busy:?}");
    assert!(busy.command().contains("-n 30"), "{}", busy.command());
}

/// The device-attributes query is answered at once. Measured on the stand:
/// the console host answers it itself (`CSI ? 61;…c`, conhost's own), so the
/// engine's answer never comes into it — what matters is that a program
/// asking is not left waiting.
#[test]
fn a_device_attributes_query_is_answered() {
    let mut launch = cmd("");
    launch.program = "powershell.exe".into();
    launch.args = vec![
        "-NoProfile".into(),
        "-Command".into(),
        "[Console]::Write([char]27 + '[c'); $r=''; while (-not $r.EndsWith('c')) { $r += [Console]::ReadKey($true).KeyChar }; Write-Host ('got' + $r.Substring(1))".into(),
    ];
    let started = Instant::now();
    let mut probe = Probe::spawn(launch);
    probe.wait_text("got[?6");
    assert!(started.elapsed() < Duration::from_secs(5), "the answer took {:?}", started.elapsed());
}

/// Shift+Enter and a lone Esc reach a console program as those keys
/// (`pty::keys`): read as console records, the way a Windows build of an
/// agent reads its keyboard. Esc comes alone and without waiting for a key
/// after it.
#[test]
fn shift_enter_and_esc_reach_a_console_program_as_keys() {
    let mut launch = cmd("");
    launch.program = "powershell.exe".into();
    launch.args = vec![
        "-NoProfile".into(),
        "-Command".into(),
        "Write-Host ready; foreach ($i in 1..2) { $k = [Console]::ReadKey($true); Write-Host ('key ' + $k.Key + ' ' + $k.Modifiers) }".into(),
    ];
    let mut probe = Probe::spawn(launch);
    probe.wait_text("ready");
    probe.session.input_key(&Key::press("enter", mods::SHIFT)).unwrap();
    probe.wait_text("key Enter Shift");
    let pressed = Instant::now();
    probe.session.input_key(&Key::press("escape", 0)).unwrap();
    probe.wait_text("key Escape 0");
    assert!(pressed.elapsed() < Duration::from_secs(1), "Esc took {:?}", pressed.elapsed());
}

/// A program Git Bash runs is no child of bash by Windows' count: MSYS's
/// `exec` starts it from a process that then ends. It is found as the
/// foreground all the same, on the session's console — and so is one the
/// shell itself was replaced by with `exec`. In a child of this test
/// without a console of its own, as the daemon runs: a process with a
/// console cannot look into another's.
#[test]
fn what_git_bash_runs_is_the_foreground() {
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        WaitForSingleObject,
    };
    let me = std::env::current_exe().unwrap();
    let args = ["--ignored", "--exact", "tests_windows::git_bash_foreground_detached"].map(String::from);
    // The child has no console to say why it failed; it writes it here.
    let report = std::env::temp_dir().join(format!("molf-detached-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&report);
    // SAFETY: set before the child starts, read only by it.
    unsafe { std::env::set_var(REPORT, &report) };
    let pid = molf_platform::windows::spawn_detached(&me, &args).unwrap();
    // SAFETY: a handle to the child, opened at once, closed by `Handle`.
    let child = molf_platform::windows::Handle::checked(unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid)
    })
    .unwrap();
    let mut code = 1u32;
    // SAFETY: the handle we hold.
    unsafe {
        WaitForSingleObject(child.raw(), INFINITE);
        GetExitCodeProcess(child.raw(), &mut code);
    }
    let said = std::fs::read_to_string(&report).unwrap_or_default();
    let _ = std::fs::remove_file(&report);
    assert_eq!(code, 0, "the detached test failed: {said}");
}

/// Where the detached half writes its failure.
const REPORT: &str = "MOLF_TEST_DETACHED_REPORT";

/// The other half of the test above: run by it, without a console.
#[test]
#[ignore = "run by what_git_bash_runs_is_the_foreground, in a process without a console"]
fn git_bash_foreground_detached() {
    // Every panic, on whatever thread and with whatever payload, is told:
    // a failure once came back with an empty report.
    let report = std::env::var_os(REPORT);
    std::panic::set_hook(Box::new(move |info| {
        if let Some(report) = &report {
            use std::io::Write as _;
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(report) {
                let _ = writeln!(file, "{info}");
            }
        }
    }));
    git_bash_foreground();
}

fn git_bash_foreground() {
    let git_sh = std::path::Path::new(r"C:\Program Files\Git\bin\sh.exe");
    if !git_sh.is_file() {
        eprintln!("no Git for Windows here; nothing to check");
        return;
    }
    let mut launch = cmd("");
    launch.program = git_sh.to_string_lossy().into_owned();
    launch.args = vec!["-i".into()];
    let mut probe = Probe::spawn(launch);
    probe.wait_text("$");
    probe.session.write(b"'C:/Program Files/Git/usr/bin/sleep.exe' 30\r").unwrap();
    let deadline = Instant::now() + PATIENCE;
    // Not the first process in front that is not the shell: drawing its
    // prompt, Git Bash forks a subshell for `__git_ps1`, a second `bash`
    // for a moment.
    let busy = loop {
        if let Some(foreground) = probe.session.foreground().filter(|f| !f.leader && f.comm == "sleep") {
            break foreground;
        }
        assert!(Instant::now() < deadline, "the sleep never showed as the foreground:\n{}", probe.screen());
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(busy.command(), "sleep 30");

    // The shell replaced by the program: MSYS keeps a stand-in of the shell
    // waiting for it, so the session lives on and the program is in front.
    let mut launch = cmd("");
    launch.program = git_sh.to_string_lossy().into_owned();
    launch.args = vec!["-i".into()];
    let mut probe = Probe::spawn(launch);
    probe.wait_text("$");
    probe.session.write(b"exec 'C:/Program Files/Git/usr/bin/sleep.exe' 31\r").unwrap();
    let deadline = Instant::now() + PATIENCE;
    let replaced = loop {
        if let Some(foreground) = probe.session.foreground().filter(|f| !f.leader && f.comm == "sleep") {
            break foreground;
        }
        assert!(Instant::now() < deadline, "the exec'd sleep never showed as the foreground:\n{}", probe.screen());
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(replaced.command(), "sleep 31");
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        probe.session.foreground().is_some_and(|f| f.comm == "sleep"),
        "the session lost its program a second after the exec:\n{}",
        probe.screen()
    );
}
