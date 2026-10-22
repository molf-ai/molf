//! A real pty and a real program in every test: what is checked is what the
//! program received and what the engine made of what it printed.
//!
//! Fixtures `exec` their last command explicitly. Left implicit, Linux's
//! `/bin/sh` does it anyway and Darwin's does not, and the test is then about
//! the shell (A18).

use super::*;
use std::path::Path;
use std::sync::mpsc;

const PATIENCE: Duration = Duration::from_secs(10);

/// A session running a `/bin/sh` script, and everything it has said so far.
struct Probe {
    session: Session,
    events: mpsc::Receiver<Event>,
    seen: Vec<Event>,
}

fn hold_here() {
    let exe = std::env::current_exe().unwrap();
    use_holder(exe.parent().and_then(Path::parent).unwrap().join("molf-session-hold"));
}

fn launch(script: &str) -> Launch {
    hold_here();
    // Canonical, because on Darwin the temp dir is a symlink and the kernel
    // reports the target.
    let mut launch = Launch::shell(std::env::temp_dir().canonicalize().expect("a temp dir"));
    launch.program = "/bin/sh".to_string();
    launch.args = vec!["-c".to_string(), script.to_string()];
    launch
}

impl Probe {
    fn start(script: &str) -> Self {
        Self::spawn(launch(script))
    }

    fn spawn(launch: Launch) -> Self {
        let (tx, events) = mpsc::channel();
        let listener: Listener = Arc::new(move |_, event| {
            let _ = tx.send(event);
        });
        let session = Session::spawn(SessionId(1), launch, listener).expect("spawn");
        Self { session, events, seen: Vec::new() }
    }

    fn screen(&self) -> String {
        frame_text(&self.session.frame())
    }

    /// Wait until the screen shows `needle`; the screen is the message if it
    /// never does.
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

    fn wait_event(&mut self, wanted: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(event) = self.seen.iter().find(|event| wanted(event)) {
                return event.clone();
            }
            assert!(Instant::now() < deadline, "the event never came; seen: {:?}", self.seen);
            self.pump(Duration::from_millis(20));
        }
    }

    fn wait_exit(&mut self) -> Exit {
        match self.wait_event(|event| matches!(event, Event::Exited(_))) {
            Event::Exited(code) => code,
            _ => unreachable!(),
        }
    }

    fn press(&self, key: &str, mods: u8) {
        self.session.input_key(&Key::press(key, mods)).expect("input");
    }
}

/// `cat -v` behind a raw tty shows every byte it was sent in a form the
/// screen can be searched for: `^[[A` for an arrow, `^C` for an interrupt
/// that did not interrupt.
fn echo_back(setup: &str) -> Probe {
    let mut probe = Probe::start(&format!("stty raw -echo; printf '{setup}ready>'; exec cat -v"));
    probe.wait_text("ready>");
    probe
}

mod events {
    use super::*;

    #[test]
    fn output_title_pwd_and_exit_arrive_as_events() {
        let mut probe = Probe::start(
            "printf 'hi there\\n'; printf '\\033]0;hello\\007'; printf '\\033]7;file://localhost/tmp/x%%20y\\007'; exit 3",
        );
        assert_eq!(probe.wait_exit(), Exit::Code(3));
        assert!(probe.seen.contains(&Event::Title("hello".into())), "{:?}", probe.seen);
        assert!(probe.seen.contains(&Event::Pwd(Some(PathBuf::from("/tmp/x y")))), "{:?}", probe.seen);
        assert_eq!(probe.seen.last(), Some(&Event::Exited(Exit::Code(3))));
        assert!(probe.screen().contains("hi there"));
        assert_eq!(probe.session.meta().title, "hello");
        assert_eq!(probe.session.cwd(), PathBuf::from("/tmp/x y"));
        assert_eq!(probe.session.exit(), Some(Exit::Code(3)));
    }

    /// DM8: a program gone before anyone looked is still a program that
    /// exited, with its code, exactly once.
    #[test]
    fn a_program_that_exits_at_once_still_reports_its_exit() {
        for round in 0..20 {
            let mut launch = launch("");
            launch.program = "true".to_string();
            launch.args.clear();
            let mut probe = Probe::spawn(launch);
            assert_eq!(probe.wait_exit(), Exit::Code(0), "round {round}");
            assert_eq!(probe.session.exit(), Some(Exit::Code(0)));
            probe.pump(Duration::from_millis(20));
            let exits = probe.seen.iter().filter(|event| matches!(event, Event::Exited(_))).count();
            assert_eq!(exits, 1, "round {round}: {:?}", probe.seen);
        }
    }

    /// A program that cannot start is an error of the start, not a session
    /// that exits with 127 a moment later.
    #[test]
    fn a_program_that_cannot_be_started_is_an_error() {
        let silent: Listener = Arc::new(|_, _| panic!("a session that never started has no events"));
        let mut missing = launch("");
        missing.program = "/nonexistent/molf-test-program".to_string();
        let error = Session::spawn(SessionId(1), missing, silent.clone()).err().expect("no program, no session");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);

        let mut nowhere = launch("");
        nowhere.cwd = PathBuf::from("/nonexistent/molf-test-folder");
        assert!(Session::spawn(SessionId(1), nowhere, silent).is_err(), "a folder that cannot be entered");
    }

    #[test]
    fn a_login_launch_names_the_program_with_a_leading_dash() {
        let mut login = launch("printf 'name=%s.\\n' \"$0\"; exit 0");
        login.login = true;
        let mut probe = Probe::spawn(login);
        assert_eq!(probe.wait_exit(), Exit::Code(0));
        assert!(probe.screen().contains("name=-sh."), "{}", probe.screen());

        let mut plain = Probe::start("printf 'name=%s.\\n' \"$0\"; exit 0");
        assert_eq!(plain.wait_exit(), Exit::Code(0));
        assert!(plain.screen().contains("name=/bin/sh."), "{}", plain.screen());
    }

    #[test]
    fn an_unset_variable_of_the_daemon_does_not_reach_the_program() {
        let script = "printf 'home=%s path=%s.\\n' \"${HOME-gone}\" \"${PATH:+kept}\"; exit 0";
        let mut unset = launch(script);
        unset.unset = vec!["HOME".to_string()];
        let mut probe = Probe::spawn(unset);
        assert_eq!(probe.wait_exit(), Exit::Code(0));
        assert!(probe.screen().contains("home=gone path=kept."), "{}", probe.screen());
    }

    /// The daemon ignores SIGPIPE, as every Rust program does; a program
    /// started from it must not inherit that, or `yes | head -1` prints
    /// "Broken pipe" and loops where a terminal's `yes` would just die.
    #[test]
    fn a_program_starts_with_default_signal_handling() {
        let mut probe = Probe::start("yes | head -n 1; grep -E '^Sig(Ign|Blk)' /proc/self/status; exit 0");
        assert_eq!(probe.wait_exit(), Exit::Code(0));
        let screen = probe.screen();
        assert!(!screen.contains("Broken pipe"), "{screen}");
        if cfg!(target_os = "linux") {
            let mask = |name: &str| {
                let line =
                    screen.lines().find(|line| line.starts_with(name)).unwrap_or_else(|| panic!("{name} in {screen}"));
                u64::from_str_radix(line[name.len()..].trim(), 16).unwrap()
            };
            assert_eq!(mask("SigIgn:") & (1 << (libc::SIGPIPE - 1)), 0, "SIGPIPE is ignored:\n{screen}");
            assert_eq!(mask("SigBlk:"), 0, "signals are blocked:\n{screen}");
        }
    }

    /// The size the window gave is the size the program reads, at the start
    /// and after a resize (W2).
    #[test]
    fn the_program_reads_the_size_it_was_given() {
        let mut launch = launch("stty size; printf 'ready>'; read line; stty size; exec sleep 30");
        launch.cols = 100;
        launch.rows = 30;
        let mut probe = Probe::spawn(launch);
        probe.wait_text("ready>");
        assert!(probe.screen().starts_with("30 100"), "{}", probe.screen());
        probe.session.resize(90, 20);
        assert_eq!(probe.session.size(), Size { cols: 90, rows: 20 });
        probe.press("enter", 0);
        probe.wait_text("20 90");
        probe.session.kill();
    }

    /// The exit of the program ends the session even if something it started
    /// still holds the terminal: the program led the pty's session, and the
    /// kernel hangs the terminal up when the leader goes.
    #[test]
    fn a_child_left_behind_does_not_hold_the_exit_back() {
        let mut probe = Probe::start("sleep 30 & exit 7");
        let started = Instant::now();
        assert_eq!(probe.wait_exit(), Exit::Code(7));
        assert!(started.elapsed() < Duration::from_secs(5), "waited for the sleep: {:?}", started.elapsed());
    }

    /// Nor does one that left the pty's session and kept the terminal open
    /// (`setsid`, a daemonising server): the hangup reaches every open file
    /// of the terminal, not only the processes of its session.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_that_left_the_session_does_not_hold_the_exit_back() {
        let mut probe = Probe::start("setsid sleep 30 & sleep 0.2; exit 7");
        let started = Instant::now();
        assert_eq!(probe.wait_exit(), Exit::Code(7));
        assert!(started.elapsed() < Duration::from_secs(5), "waited for the sleep: {:?}", started.elapsed());
    }

    #[test]
    fn the_foreground_process_is_visible_from_the_kernel() {
        let probe = Probe::start("exec sleep 5");
        let deadline = Instant::now() + PATIENCE;
        let foreground = loop {
            match probe.session.foreground() {
                Some(foreground) if foreground.comm == "sleep" => break foreground,
                other => assert!(Instant::now() < deadline, "the foreground stayed {other:?}"),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(foreground.cwd, Some(Path::new(&std::env::temp_dir()).canonicalize().unwrap()));
        probe.session.kill();
    }

    #[test]
    fn pwd_uris_decode() {
        let decode = |raw: &str| decode_pwd(raw.as_bytes()).map(|location| location.path);
        assert_eq!(decode(""), None);
        assert_eq!(decode("file://host/a/b"), Some(PathBuf::from("/a/b")));
        assert_eq!(decode("file:///a/b"), Some(PathBuf::from("/a/b")));
        assert_eq!(decode("/plain"), Some(PathBuf::from("/plain")));
        assert_eq!(decode("file://h/a%20b/%C3%A9"), Some(PathBuf::from("/a b/é")));
        assert_eq!(decode("kitty-shell-cwd://desktop/home/v/work/uprj"), Some(PathBuf::from("/home/v/work/uprj")));
        assert_eq!(decode("kitty-shell-cwd://desktop"), None, "no path after the host");
    }

    /// A shell over ssh reports the remote folder (T13). The same path here
    /// is some other folder, or none.
    #[test]
    fn a_folder_on_another_machine_is_not_a_folder_here() {
        let here = |raw: &str| decode_pwd(raw.as_bytes()).and_then(Location::here);
        assert_eq!(here("file:///tmp"), Some(PathBuf::from("/tmp")));
        assert_eq!(here("file://localhost/tmp"), Some(PathBuf::from("/tmp")));
        assert_eq!(here(&format!("file://{}/tmp", molf_platform::host::name())), Some(PathBuf::from("/tmp")));
        assert_eq!(here("/tmp"), Some(PathBuf::from("/tmp")), "a bare path names no machine");
        assert_eq!(here("file://surely-not-this-machine.example/tmp"), None);
        assert_eq!(here("kitty-shell-cwd://surely-not-this-machine.example/tmp"), None);
    }

    /// A `%` followed by a multi-byte character used to be sliced through the
    /// middle of it — a panic inside the engine's callback, which aborts the
    /// daemon. A `%` that is not an escape stays a `%`.
    #[test]
    fn a_broken_percent_escape_is_kept_as_it_is() {
        let decode = |raw: &str| decode_pwd(raw.as_bytes()).map(|location| location.path);
        assert_eq!(decode("file://h/%aé"), Some(PathBuf::from("/%aé")));
        assert_eq!(decode("file://h/é%"), Some(PathBuf::from("/é%")));
        assert_eq!(decode("file://h/a%2"), Some(PathBuf::from("/a%2")));
        assert_eq!(decode("file://h/%zz"), Some(PathBuf::from("/%zz")));
        assert_eq!(decode("file://%zz%c3/a"), Some(PathBuf::from("/a")), "a broken host is still a host");
    }

    /// A directory name is bytes, not text: one that is not UTF-8 comes
    /// through whole, whether escaped in a URI or sent bare.
    #[test]
    fn a_path_that_is_not_utf8_survives() {
        use std::os::unix::ffi::OsStrExt;
        let expected = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/caf\xe9"));
        assert_eq!(decode_pwd(b"file://h/tmp/caf%E9").map(|l| l.path), Some(expected.clone()));
        assert_eq!(decode_pwd(b"/tmp/caf\xe9").map(|l| l.path), Some(expected));
    }

    /// What the workspace tests rely on: a program that prints nothing sends
    /// nothing until it is killed. If this fails, the pty thread is waking
    /// the interface for a reason worth knowing.
    #[test]
    fn a_silent_program_sends_no_events_until_killed() {
        let mut launch = launch("");
        launch.program = "cat".to_string();
        launch.args.clear();
        let probe = Probe::spawn(launch);
        std::thread::sleep(Duration::from_millis(400));
        let early: Vec<Event> = probe.events.try_iter().collect();
        assert!(early.is_empty(), "events before anything happened: {early:?}");
        probe.session.kill();
        assert!(probe.events.recv_timeout(Duration::from_millis(500)).is_err(), "nothing after a kill");
        assert!(!probe.session.is_alive());
    }

    /// What a program says on its way out after a kill is not delivered
    /// either: the engine's own events go through the same gate as output.
    #[test]
    fn a_program_that_speaks_on_hangup_is_not_heard_after_a_kill() {
        let mut probe = Probe::start(
            "trap 'printf \"\\033]0;bye\\007\\a\"; exit 0' HUP; printf 'ready>'; while :; do sleep 0.05; done",
        );
        probe.wait_text("ready>");
        probe.pump(Duration::from_millis(50));
        probe.session.kill();
        let deadline = Instant::now() + PATIENCE;
        while probe.session.is_alive() {
            assert!(Instant::now() < deadline, "the program never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
        // The reader did see the title, so its silence is the gate's doing.
        assert_eq!(probe.session.meta().title, "bye");
        let late: Vec<Event> = probe.events.try_iter().collect();
        assert!(late.is_empty(), "events after the kill: {late:?}");
    }

    /// The hangup reaches the whole group, not only the shell that leads it:
    /// a non-interactive `sh` does not pass a SIGHUP on, and the `sleep` it
    /// waits for would otherwise keep the pty.
    #[test]
    fn a_kill_reaches_what_the_program_is_running() {
        let mut probe = Probe::start("printf 'up>'; sleep 30; echo survived");
        probe.wait_text("up>");
        let deadline = Instant::now() + PATIENCE;
        let sleep = loop {
            // Not the foreground call: without job control both share a group.
            let found = std::process::Command::new("pgrep").args(["-P", &probe.session.child.to_string()]).output();
            let pid = found.ok().and_then(|out| String::from_utf8_lossy(&out.stdout).trim().parse::<i32>().ok());
            if let Some(pid) = pid {
                break pid;
            }
            assert!(Instant::now() < deadline, "sh never started its sleep");
            std::thread::sleep(Duration::from_millis(20));
        };

        probe.session.kill();
        let deadline = Instant::now() + PATIENCE;
        while unsafe { libc::kill(sleep, 0) } == 0 {
            assert!(Instant::now() < deadline, "the sleep outlived the kill");
            std::thread::sleep(Duration::from_millis(20));
        }
        while probe.session.is_alive() {
            assert!(Instant::now() < deadline, "the session never noticed");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!probe.screen().contains("survived"));
    }
}

mod keys {
    use super::*;

    #[test]
    fn ctrl_c_interrupts() {
        let mut probe = Probe::start("printf 'ready>'; exec cat");
        probe.wait_text("ready>");
        probe.press("c", mods::CTRL);
        assert_eq!(probe.wait_exit(), Exit::Signal(libc::SIGINT));
    }

    #[test]
    fn arrows_follow_the_cursor_key_mode_of_the_program() {
        let mut normal = echo_back("");
        normal.press("up", 0);
        normal.wait_text("^[[A");
        normal.session.kill();

        let mut application = echo_back("\\033[?1h");
        application.press("up", 0);
        application.wait_text("^[OA");
        application.session.kill();
    }

    #[test]
    fn a_legacy_program_gets_ctrl_t_for_ctrl_shift_t() {
        let mut probe = echo_back("");
        probe.press("t", mods::CTRL | mods::SHIFT);
        probe.press("x", 0);
        let screen = probe.wait_text("x");
        assert!(screen.contains("ready>^Tx"), "{screen}");
        probe.session.kill();
    }

    #[test]
    fn a_kitty_keyboard_program_tells_the_keys_apart() {
        let mut probe = echo_back("\\033[>1u");
        probe.press(";", mods::CTRL);
        probe.press("enter", mods::ALT);
        probe.press("t", mods::CTRL | mods::SHIFT);
        let screen = probe.wait_text("^[[116;6u");
        assert!(screen.contains("ready>^[[59;5u^[[13;3u^[[116;6u"), "{screen}");
        probe.session.kill();
    }

    #[test]
    fn a_release_means_nothing_to_a_legacy_program() {
        let mut probe = echo_back("");
        let release = |key: &str| Key { key: key.into(), mods: 0, text: None, action: KeyAction::Release };
        probe.session.input_key(&release("a")).unwrap();
        probe.session.input_key(&release("up")).unwrap();
        probe.session.input_key(&Key { text: Some("b".into()), ..Key::press("b", 0) }).unwrap();
        let screen = probe.wait_text("b");
        assert!(screen.contains("ready>b"), "{screen}");
        probe.session.kill();
    }

    #[test]
    fn committed_text_goes_through_as_it_is() {
        let mut probe = Probe::start("stty raw -echo; printf 'ready>'; exec cat");
        probe.wait_text("ready>");
        probe.session.input_text("привет, 日本語!").unwrap();
        probe.wait_text("!");
        let bar = probe.session.scrollbar();
        let text = probe.session.read_text(Pos { row: 0, col: 0 }, Pos { row: bar.total - 1, col: 79 }).unwrap();
        assert_eq!(text, "ready>привет, 日本語!");
        probe.session.kill();
    }

    #[test]
    fn a_key_press_returns_the_viewport_to_the_bottom() {
        let mut probe = Probe::start("seq 1 200; stty raw -echo; printf 'ready>'; exec cat -v");
        probe.wait_text("ready>");
        probe.session.scroll(Scroll::By(-50));
        assert!(!probe.session.scrollbar().at_bottom());

        let release = Key { action: KeyAction::Release, ..Key::press("a", 0) };
        probe.session.input_key(&release).unwrap();
        assert!(!probe.session.scrollbar().at_bottom(), "letting go of a key is not typing");

        probe.seen.clear();
        probe.press("up", 0);
        assert!(probe.session.scrollbar().at_bottom());
        // The picture changed without the program printing; whoever draws it
        // has to hear.
        probe.wait_event(|event| *event == Event::Output);
        probe.session.kill();
    }
}

mod paste_mouse_focus {
    use super::*;

    #[test]
    fn a_paste_is_bracketed_only_for_a_program_that_enabled_it() {
        let mut plain = echo_back("");
        plain.session.paste(b"one\ntwo").unwrap();
        let screen = plain.wait_text("two");
        assert!(screen.contains("ready>one^Mtwo"), "{screen}");
        assert!(!screen.contains("200~"), "{screen}");
        plain.session.kill();

        let mut bracketed = echo_back("\\033[?2004h");
        bracketed.session.paste(b"one two").unwrap();
        let screen = bracketed.wait_text("201~");
        assert!(screen.contains("ready>^[[200~one two^[[201~"), "{screen}");
        bracketed.session.kill();
    }

    #[test]
    fn the_mouse_is_sent_only_to_a_program_in_a_mouse_mode() {
        let click = Mouse {
            kind: MouseKind::Press,
            button: MouseButton::Left,
            mods: 0,
            x: 2.0 * 8.0 + 1.0,
            y: 16.0 + 1.0,
            cell_width: 8.0,
            cell_height: 16.0,
        };

        let mut deaf = echo_back("");
        assert!(!deaf.session.mouse_reporting());
        deaf.session.input_mouse(&click).unwrap();
        deaf.press("x", 0);
        let screen = deaf.wait_text("x");
        assert!(screen.contains("ready>x"), "{screen}");
        assert!(!deaf.session.frame().mouse);
        deaf.session.kill();

        let mut listening = echo_back("\\033[?1000h\\033[?1006h");
        assert!(listening.session.mouse_reporting());
        assert!(listening.session.frame().mouse, "the frame carries the mode the window acts on");
        listening.session.input_mouse(&click).unwrap();
        listening.session.input_mouse(&Mouse { kind: MouseKind::Release, ..click }).unwrap();
        let screen = listening.wait_text("3;2m");
        assert!(screen.contains("ready>^[[<0;3;2M^[[<0;3;2m"), "{screen}");
        listening.session.kill();
    }

    #[test]
    fn leaving_the_mouse_mode_shows_in_the_frame() {
        let mut probe = Probe::start("printf '\\033[?1002hon>'; sleep 0.3; printf '\\033[?1002loff>'; exec sleep 30");
        probe.wait_text("on>");
        assert!(probe.session.frame().mouse);
        probe.wait_text("off>");
        assert!(!probe.session.frame().mouse);
        assert!(!probe.session.mouse_reporting());
        probe.session.kill();
    }

    #[test]
    fn focus_is_reported_only_to_a_program_that_asked() {
        let mut deaf = echo_back("");
        deaf.session.input_focus(true).unwrap();
        deaf.press("x", 0);
        assert!(deaf.wait_text("x").contains("ready>x"));
        deaf.session.kill();

        let mut listening = echo_back("\\033[?1004h");
        listening.session.input_focus(true).unwrap();
        listening.session.input_focus(false).unwrap();
        assert!(listening.wait_text("^[[O").contains("ready>^[[I^[[O"));
        listening.session.kill();
    }
}

mod queue {
    use super::*;

    /// PR12: no way in ever waits for the program, and what does not fit is
    /// refused whole.
    #[test]
    fn input_to_a_program_that_does_not_read_queues_and_then_refuses() {
        let mut probe = Probe::start("printf 'up>'; exec sleep 30");
        probe.wait_text("up>");

        // Far more than a pty buffer holds, so the writer is stuck from the
        // first piece on; every call still has to come straight back.
        let piece = vec![b'x'; 4 * 1024 * 1024];
        let started = Instant::now();
        let mut accepted = 0usize;
        let refused = loop {
            match probe.session.paste(&piece) {
                Ok(()) => accepted += 1,
                Err(error) => break error,
            }
            assert!(accepted <= MAX_QUEUED_INPUT_BYTES / piece.len(), "the queue has no end");
        };
        assert_eq!(refused, InputError::QueueFull);
        assert!(started.elapsed() < Duration::from_secs(5), "pasting waited: {:?}", started.elapsed());
        assert!(accepted >= MAX_QUEUED_INPUT_BYTES / piece.len() - 1, "only {accepted} pieces fit");

        // Refused whole: not one byte of the piece that did not fit.
        let queued = probe.session.queued_input_bytes();
        assert!(queued <= MAX_QUEUED_INPUT_BYTES);
        assert_eq!(queued % piece.len(), 0, "a part of a paste was queued: {queued}");
        assert!(queued >= (accepted - 1) * piece.len());
        assert_eq!(probe.session.paste(&piece), Err(InputError::QueueFull));
        assert_eq!(probe.session.queued_input_bytes(), queued);
        // What could never fit says so, rather than inviting a retry.
        let enormous = vec![b'x'; MAX_QUEUED_INPUT_BYTES + 1];
        assert_eq!(probe.session.write(&enormous), Err(InputError::TooLarge));
        assert_eq!(probe.session.queued_input_bytes(), queued);

        // A key is input like any other; one that fits is still taken.
        if queued < MAX_QUEUED_INPUT_BYTES {
            probe.press("a", 0);
        }

        probe.session.kill();
        assert_eq!(probe.session.write(b"x"), Err(InputError::Exited));
        // What waited is dropped at once; the piece the writer was stuck on
        // goes when the dying program lets go of the pty.
        let deadline = Instant::now() + PATIENCE;
        while probe.session.queued_input_bytes() > 0 {
            assert!(Instant::now() < deadline, "{} bytes held for nobody", probe.session.queued_input_bytes());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn input_after_the_exit_is_refused() {
        let mut probe = Probe::start("exit 0");
        probe.wait_exit();
        assert_eq!(probe.session.input_key(&Key::press("a", 0)), Err(InputError::Exited));
        assert_eq!(probe.session.paste(b"text"), Err(InputError::Exited));
    }

    /// The engine answers a program's queries through the same queue, in
    /// order with what is typed.
    #[test]
    fn the_engine_replies_to_queries() {
        // A cursor position report, read back by the shell and shown.
        let mut probe = Probe::start(
            "stty raw -echo; printf 'abc\\033[6n'; dd bs=1 count=6 2>/dev/null | od -c | head -n 1; exec sleep 30",
        );
        let screen = probe.wait_text("R");
        assert!(screen.contains("033   [   1   ;   4   R"), "{screen}");
        probe.session.kill();
    }
}

mod history {
    use super::*;

    #[test]
    fn the_viewport_moves_through_history() {
        let mut launch = launch("seq 1 200");
        launch.rows = 10;
        launch.cols = 40;
        let mut probe = Probe::spawn(launch);
        probe.wait_exit();
        let session = &probe.session;

        let bottom = frame_text(&session.frame());
        let bar = session.scrollbar();
        assert!(bar.total > 10, "history should be deeper than the screen: {bar:?}");
        assert!(bar.at_bottom(), "a fresh session sits at the bottom");

        session.scroll(Scroll::By(-20));
        let scrolled = frame_text(&session.frame());
        assert_ne!(bottom, scrolled, "the screen must change when the viewport moves");
        assert!(!session.scrollbar().at_bottom());

        session.scroll(Scroll::Top);
        assert_eq!(session.scrollbar().offset, 0);

        // The row space of a scrollbar's offset and the row space of an
        // absolute scroll are the same one, which is what makes dragging a
        // thumb land where the thumb was let go.
        session.scroll(Scroll::Row(50));
        assert_eq!(session.scrollbar().offset, 50);

        session.scroll(Scroll::Bottom);
        assert!(session.scrollbar().at_bottom());
        assert_eq!(frame_text(&session.frame()), bottom, "back where it started");
    }

    #[test]
    fn search_finds_a_marker_deep_in_history_and_moves_between_matches() {
        let mut launch = launch("seq 1 2500; echo 'The MARKER-xyz line'; seq 2501 5000; echo 'marker-XYZ again'");
        launch.rows = 20;
        let mut probe = Probe::spawn(launch);
        probe.wait_exit();
        let session = &probe.session;

        let newest = session.search("marker-xyz", Direction::Backward).expect("the newest match");
        assert_eq!((newest.col, newest.len), (0, 10));
        assert!(session.scrollbar().at_bottom(), "it was on screen already");

        let older = session.search("marker-xyz", Direction::Backward).expect("the one in the middle");
        assert_eq!((older.pos.row, older.col, older.len), (2500, 4, 10));
        let bar = session.scrollbar();
        assert!(!bar.at_bottom());
        assert_eq!(older.row as u64 + bar.offset, 2500);
        let shown = frame_text(&session.frame());
        assert_eq!(shown.lines().nth(older.row as usize), Some("The MARKER-xyz line"), "{shown}");

        let next = session.search("marker-xyz", Direction::Forward).expect("forward again");
        assert_eq!(next.pos, newest.pos);
        let wrapped = session.search("marker-xyz", Direction::Forward).expect("around the end");
        assert_eq!(wrapped.pos, older.pos);

        // A longer query stays on the match it stands on.
        let longer = session.search("marker-xyz line", Direction::Backward).expect("still there");
        assert_eq!((longer.pos, longer.len), (older.pos, 15));

        assert_eq!(session.search("no-such-marker", Direction::Backward), None);
        assert!(!session.scrollbar().at_bottom(), "a miss leaves the viewport alone");
        session.search_close();
        assert!(session.scrollbar().at_bottom());
    }

    #[test]
    fn a_soft_wrapped_line_reads_back_as_one_line() {
        let long = "0123456789".repeat(15);
        let mut launch = launch(&format!("echo before; echo {long}; echo after"));
        launch.cols = 40;
        let mut probe = Probe::spawn(launch);
        probe.wait_exit();
        let session = &probe.session;

        let bar = session.scrollbar();
        let revision = session.history_revision();
        let text = session.read_text_at(revision, Pos { row: 0, col: 0 }, Pos { row: bar.total - 1, col: 39 });
        assert_eq!(text, Ok(format!("before\n{long}\nafter")));
        assert_eq!(session.read_text((1, 38), (2, 1)).as_deref(), Some("8901"));
        assert_eq!(session.read_text(Pos { row: 0, col: 0 }, Pos { row: 9000, col: 0 }), None);

        // After a reflow the same numbers name other rows, and say so.
        session.resize(60, 24);
        assert_eq!(
            session.read_text_at(revision, Pos { row: 0, col: 0 }, Pos { row: 1, col: 0 }),
            Err(ReadError::Stale)
        );
        let text = session.read_text(Pos { row: 0, col: 0 }, Pos { row: 4, col: 59 });
        assert_eq!(text, Some(format!("before\n{long}\nafter")), "and the line is still one line");
    }

    #[test]
    fn the_theme_reaches_the_ansi_colours() {
        let mut palette = [Rgb::default(); 16];
        palette[2] = Rgb { r: 1, g: 2, b: 3 };
        let mut launch = launch("printf '\\033[32mgreen\\033[0m'");
        launch.palette = Some(palette);
        let mut probe = Probe::spawn(launch);
        probe.wait_exit();
        let colour = |session: &Session| {
            session.frame().rows[0].iter().find(|span| span.text.starts_with("green")).and_then(|span| span.fg)
        };
        assert_eq!(colour(&probe.session), Some(palette[2]));
        palette[2] = Rgb { r: 9, g: 8, b: 7 };
        probe.session.set_palette(palette);
        assert_eq!(colour(&probe.session), Some(palette[2]), "what is already printed follows the theme");
    }
}

mod mirror {
    use super::*;

    fn replay(items: Vec<Mirrored>) -> String {
        let mut replica: Option<Term> = None;
        for item in items {
            match item {
                Mirrored::Snapshot(bytes) => {
                    replica = Some(Term::restore(&bytes, 10_000).expect("the snapshot decodes"))
                }
                Mirrored::Output(bytes) => replica.as_mut().expect("a snapshot first").feed(&bytes),
                Mirrored::Resize { cols, rows } => replica.as_mut().expect("a snapshot first").resize(cols, rows),
            }
        }
        let mut renderer = Renderer::new();
        renderer.update(&replica.expect("a snapshot"));
        frame_text(&renderer.frame())
    }

    #[test]
    fn a_snapshot_and_what_follows_it_rebuild_the_engine() {
        let mut probe = Probe::start(
            "printf 'before\\n\\033[1;31mhalf'; read line; printf ' after %s\\n' \"$line\"; exec sleep 30",
        );
        probe.wait_text("before");
        let mirror = probe.session.mirror(Box::new(|| {})).expect("a mirror");
        probe.session.resize(40, 6);
        probe.session.write(b"typed\r").unwrap();
        probe.wait_text("after typed");
        let items = mirror.take().expect("nothing lost");
        assert!(matches!(items.first(), Some(Mirrored::Snapshot(_))), "the snapshot comes first");
        assert!(items.contains(&Mirrored::Resize { cols: 40, rows: 6 }));
        assert_eq!(replay(items), probe.screen());
    }

    #[test]
    fn a_mirror_that_falls_too_far_behind_is_lost() {
        let mut probe = Probe::start(
            "printf 'ready\\n'; read line; head -c 9000000 /dev/zero | tr '\\0' a; printf 'done\\n'; exec sleep 30",
        );
        probe.wait_text("ready");
        let woken = Arc::new(AtomicU64::new(0));
        let counter = woken.clone();
        let mirror = probe
            .session
            .mirror(Box::new(move || {
                counter.fetch_add(1, Ordering::Relaxed);
            }))
            .expect("a mirror");
        probe.session.write(b"go\r").unwrap();
        probe.wait_text("done");
        assert!(woken.load(Ordering::Relaxed) > 0);
        assert_eq!(mirror.take(), Err(Lost));
        let again = probe.session.mirror(Box::new(|| {})).expect("a fresh mirror");
        assert_eq!(replay(again.take().expect("a fresh start")), probe.screen());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn another_program_cannot_keep_a_terminal_slave_open() {
    use std::{
        io::Read,
        process::{Command, Stdio},
        sync::mpsc,
        time::Duration,
    };
    let (mut master, slave) = super::open_terminal(Size::new(80, 24)).unwrap();
    let mut other = Command::new("sleep")
        .arg("10")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    drop(slave);
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let _ = tx.send(master.read(&mut [0u8; 1]));
    });
    let result = rx.recv_timeout(Duration::from_secs(2));
    let still_running = other.try_wait().unwrap().is_none();
    let _ = other.kill();
    let _ = other.wait();
    reader.join().unwrap();
    assert!(still_running, "the unrelated process must still hold any inherited descriptors");
    assert!(
        matches!(result, Ok(Err(ref error)) if error.raw_os_error() == Some(libc::EIO)),
        "closing our slave must hang up the master without waiting for another process: {result:?}"
    );
}

mod colours {
    use super::*;

    /// A session restored by a new daemon starts without the theme's colours,
    /// and gets them from the window afterwards (DM13, T11): the next frame
    /// must carry them, not the engine's defaults from the start.
    #[test]
    fn colours_set_after_the_first_frame_reach_the_next_one() {
        let mut probe = Probe::start("echo ready; exec sleep 5");
        probe.wait_text("ready");
        let before = probe.session.frame();
        let (fg, bg) = (Rgb { r: 1, g: 2, b: 3 }, Rgb { r: 250, g: 251, b: 252 });
        probe.session.set_colors(fg, bg);
        let after = probe.session.frame();
        assert_ne!((before.fg, before.bg), (fg, bg));
        assert_eq!((after.fg, after.bg), (fg, bg));
    }
}

#[test]
#[ignore = "measurement"]
fn measure_spawn_and_end() {
    hold_here();
    let (tx, rx) = mpsc::channel();
    let listener: Listener = Arc::new(move |_, event| {
        let _ = tx.send(event);
    });
    let warm = Session::spawn(SessionId(8), launch("exec sleep 30"), Arc::new(|_, _| {})).unwrap();
    drop(warm);
    let mut launch = launch("echo hi; exec sleep 30");
    launch.program = "/bin/sh".into();
    let start = Instant::now();
    let session = Session::spawn(SessionId(9), launch, listener).unwrap();
    let spawned = start.elapsed();
    while !frame_text(&session.frame()).contains("hi") {
        std::thread::sleep(Duration::from_millis(5));
    }
    let shown = start.elapsed();
    let killed = Instant::now();
    session.shared.silenced.store(false, Ordering::SeqCst);
    let _ = session.shared.control.hang_up();
    while !matches!(rx.recv_timeout(Duration::from_secs(5)), Ok(Event::Exited(_)) | Err(_)) {}
    eprintln!("spawn {spawned:?}, first output {shown:?}, hangup to exit {:?}", killed.elapsed());
}

#[test]
#[ignore = "measurement"]
fn measure_login_shell_prompt() {
    hold_here();
    let warm = Session::spawn(SessionId(8), launch("exec sleep 30"), Arc::new(|_, _| {})).unwrap();
    drop(warm);
    let mut launch = Launch::shell(std::env::temp_dir().canonicalize().unwrap());
    launch.login = true;
    let start = Instant::now();
    let session = Session::spawn(SessionId(9), launch, Arc::new(|_, _| {})).unwrap();
    while session.meta().bytes == 0 && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
    eprintln!("login shell first output after {:?}", start.elapsed());
}
