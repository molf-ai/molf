//! What a Unix terminal does with a `/bin/sh` script in it: signals, the
//! process group and its hang-up, the slave, and what the shell itself does.
//!
//! Fixtures `exec` their last command explicitly. Left implicit, Linux's
//! `/bin/sh` does it anyway and Darwin's does not, and the test is then about
//! the shell.

use std::path::Path;

use super::*;

/// A session running a `/bin/sh` script.
fn launch(script: &str) -> Launch {
    let mut launch = Launch::shell(temp(), hold());
    launch.program = "/bin/sh".to_string();
    launch.args = vec!["-c".to_string(), script.to_string()];
    launch
}

impl Probe {
    fn start(script: &str) -> Self {
        Self::spawn(launch(script))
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

    /// A child that left the pty's session and kept the terminal open
    /// (`setsid`, a daemonising server) does not hold the exit back either:
    /// the hangup reaches every open file of the terminal, not only
    /// the processes of its session.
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

    /// A shell over ssh reports the remote folder. The same path here
    /// is some other folder, or none.
    #[test]
    fn a_folder_on_another_machine_is_not_a_folder_here() {
        let here = |raw: &str| decode_pwd(raw.as_bytes()).and_then(Location::here);
        assert_eq!(here("file:///tmp"), Some(PathBuf::from("/tmp")));
        assert_eq!(here("file://localhost/tmp"), Some(PathBuf::from("/tmp")));
        assert_eq!(here(&format!("file://{}/tmp", molf_platform::system::hostname())), Some(PathBuf::from("/tmp")));
        assert_eq!(here("/tmp"), Some(PathBuf::from("/tmp")), "a bare path names no machine");
        assert_eq!(here("file://surely-not-this-machine.example/tmp"), None);
        assert_eq!(here("kitty-shell-cwd://surely-not-this-machine.example/tmp"), None);
    }

    /// A `%` followed by a multi-byte character is not sliced through the
    /// middle of it — that would be a panic inside the engine's callback,
    /// which aborts the daemon. A `%` that is not an escape stays a `%`.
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
            let found = std::process::Command::new("pgrep")
                .args(["-P", &probe.session.terminal.child_id().to_string()])
                .output();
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

    /// No way in ever waits for the program, and what does not fit is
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

    /// Claude Code asks for the status protocol and sends DA1 behind the
    /// question: the answer must come first, or the protocol reads as
    /// unsupported.
    #[test]
    fn the_status_query_is_answered_before_the_da1_behind_it() {
        let mut probe = Probe::start(
            "stty raw -echo; printf '\\033]7501;?\\007\\033[c'; dd bs=1 count=10 2>/dev/null | od -c | head -n 1; \
             echo end; exec sleep 30",
        );
        let screen = probe.wait_text("end");
        assert!(screen.contains("033   ]   7   5   0   1   ;   ?"), "{screen}");
        probe.session.kill();
    }

    #[test]
    fn a_status_report_and_a_prompt_mark_arrive_as_events() {
        let mut probe =
            Probe::start("printf '\\033]7501;state=working:app=codex\\033\\\\\\033]133;A\\007'; exec sleep 30");
        let status = probe.wait_event(|event| matches!(event, Event::Status(_)));
        let Event::Status(report) = status else { unreachable!() };
        assert_eq!((report.state, report.app.as_deref()), (StatusState::Working, Some("codex")));
        probe.wait_event(|event| *event == Event::Prompt);
        probe.session.kill();
    }
}

/// What a Unix daemon after this one must not do again: answer a query,
/// ring a bell. Windows' console host answers the device-attributes query
/// itself, so the test is this system's.
mod adoption {
    use super::super::adoption::{listener, socket_of};
    use super::*;

    /// What the daemon before had read is fed without answers: a query in
    /// it gets no reply, a bell in it rings nobody.
    #[test]
    fn output_the_daemon_before_read_is_fed_quietly() {
        let script = "stty raw -echo; printf '\\033[c\\007quiet>'; exec cat -v";
        let launch = launch(script);
        let id = PtyId(103);
        let (tx, events) = mpsc::channel();
        let first = Session::spawn(id, launch.clone(), Arc::new(move |_, event| drop(tx.send(event)))).unwrap();
        let mut first = Probe { session: first, events, seen: Vec::new() };
        // The first daemon answered the query, and `cat -v` showed the
        // answer: it was read, all of it.
        first.wait_text("^[[?");
        let read = first.session.fed();
        first.session.abandon();
        let pending = Session::connect(&socket_of(&launch), PATIENCE).unwrap();
        let (listen, events) = listener();
        let adopted = Session::adopt(pending, id, &launch, read, listen).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let seen: Vec<Event> = events.try_iter().collect();
        assert!(!seen.contains(&Event::Bell), "{seen:?}");
        assert_eq!(adopted.session.queued_input_bytes(), 0);
        let screen = frame_text(&adopted.session.frame());
        assert_eq!(screen.matches("^[[?").count(), 1, "a second reply reached the program: {screen}");
        adopted.session.kill();
    }
}

mod cell {
    use super::*;

    /// The pixels of a cell come with the size, and the program is
    /// told the same by the pty (`TIOCGWINSZ`) and by the engine
    /// (`CSI 16 t`) — a picture sized by one and placed by the other would
    /// not fit. Until a window says its own, the cell is the nominal one.
    #[test]
    fn the_program_reads_the_cell_the_terminal_was_sized_with() {
        let mut probe =
            Probe::run(&["pixels", "print", "ready>", "read-line", "pixels", "print", "\\e[16t", "sleep", "30"]);
        let screen = probe.wait_text("ready>");
        assert!(screen.starts_with("384 640"), "24 rows of 16, 80 columns of 8: {screen}");

        let cell = CellPixels { width: 9, height: 19 };
        probe.session.resize(90, 20, cell);
        assert_eq!(probe.session.size(), Size::new(90, 20).with_cell(cell));
        probe.session.write(b"\r").unwrap();
        probe.wait_text("380 810");
        // The engine's answer comes back through the pty, whose line
        // discipline echoes it: `^[` is the escape.
        probe.wait_text("^[[6;19;9t");
        probe.session.kill();
    }

    /// A cell too large for its grid to be told in a pty's sixteen bits is
    /// made the largest that fits, for the pty and the engine alike: the
    /// program hears one size, whichever way it asks.
    #[test]
    fn a_cell_too_large_for_the_pty_is_the_same_smaller_one_for_both() {
        let mut probe = Probe::run(&["print", "ready>", "read-line", "pixels", "print", "\\e[14t", "sleep", "30"]);
        probe.wait_text("ready>");
        probe.session.resize(1500, 100, CellPixels { width: 1024, height: 1024 });
        // 65535 / 1500 and 65535 / 100.
        let cell = CellPixels { width: 43, height: 655 };
        assert_eq!(probe.session.size(), Size::new(1500, 100).with_cell(cell));
        probe.session.write(b"\r").unwrap();
        probe.wait_text("65500 64500");
        probe.wait_text("^[[4;65500;64500t");
        probe.session.kill();
    }

    /// A session taken over keeps the cell of whoever showed it last: the
    /// engine comes back with it from the snapshot, as the pty kept it.
    #[test]
    fn a_session_taken_over_keeps_its_cell() {
        use super::super::adoption::{listener, socket_of};
        let launch = launch("printf 'here>'; exec sleep 30");
        let id = PtyId(104);
        let (tx, events) = mpsc::channel();
        let first = Session::spawn(id, launch.clone(), Arc::new(move |_, event| drop(tx.send(event)))).unwrap();
        let mut first = Probe { session: first, events, seen: Vec::new() };
        first.wait_text("here>");
        let cell = CellPixels { width: 11, height: 23 };
        first.session.resize(100, 30, cell);
        let read = first.session.fed();
        first.session.abandon();
        let pending = Session::connect(&socket_of(&launch), PATIENCE).unwrap();
        let (listen, _events) = listener();
        let adopted = Session::adopt(pending, id, &launch, read, listen).unwrap();
        assert_eq!(adopted.session.size(), Size::new(100, 30).with_cell(cell));
        adopted.session.kill();
    }
}

mod images {
    use super::*;

    /// A picture a program drew comes with the rows it stands on, by
    /// absolute row and in the cell the terminal is sized with — and with
    /// the rows around the viewport as with the viewport itself, so a
    /// client that asked for rows around holds the pictures on them before
    /// it scrolls there.
    #[test]
    fn a_picture_comes_with_the_rows_it_stands_on() {
        // One pixel of RGBA over two cells by two, on the second row.
        let picture = "\\e_Ga=T,f=32,s=1,v=1,i=1,c=2,r=2;AQIDBA==\\e\\\\";
        let mut probe = Probe::run(&[
            "print",
            "one\\n",
            "print",
            picture,
            "print",
            "\\nready>",
            "read-line",
            "lines",
            "1",
            "60",
            "print",
            "done>",
            "sleep",
            "30",
        ]);
        probe.wait_text("ready>");
        let snapshot = probe.session.frame_snapshot(0);
        assert_eq!(snapshot.cell, CellPixels::NOMINAL);
        let [placed] = snapshot.frame.images.as_slice() else { panic!("one picture: {:?}", snapshot.frame.images) };
        assert_eq!((placed.row, placed.col, placed.cols, placed.rows), (1, 0, 2, 2));
        assert_eq!((placed.width, placed.height), (16, 32), "two nominal cells each way");
        let placed = *placed;

        // Sixty lines push it out of the viewport and into the history.
        probe.session.write(b"\r").unwrap();
        probe.wait_text("done>");
        assert!(probe.session.frame_snapshot(0).frame.images.is_empty(), "no row of it is on view");
        assert_eq!(
            probe.session.frame_snapshot(100).frame.images,
            [placed],
            "the rows around bring it, on the row it had"
        );

        // Another window's cell: the same cells, counted in other pixels.
        probe.session.resize(80, 24, CellPixels { width: 10, height: 20 });
        let resized = probe.session.frame_snapshot(100);
        assert_eq!(resized.cell, CellPixels { width: 10, height: 20 });
        assert_eq!((resized.frame.images[0].cols, resized.frame.images[0].rows), (2, 2));
        assert_eq!((resized.frame.images[0].width, resized.frame.images[0].height), (20, 40));
        probe.session.kill();
    }
}
