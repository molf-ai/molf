//! A real terminal and a real program in every test: what is checked is what
//! the program received, what the engine made of what it printed, and how the
//! session ends.
//!
//! The tests here run on every system, and the program in them is
//! `examples/probe.rs` — the same program everywhere, so the test is about the
//! session and not about which shell printed. What is about one system's
//! mechanism stays with that system: signals, process groups, the slave's
//! hang-up and the shell's own behaviour on Unix (`unix.rs`); job objects,
//! the registry, console keys and the console host's own answers on Windows
//! (`windows.rs`).

use super::*;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

const PATIENCE: Duration = Duration::from_secs(15);

/// A session and everything it has said so far.
struct Probe {
    session: Session,
    events: mpsc::Receiver<Event>,
    seen: Vec<Event>,
}

/// `examples/probe.rs`, built by `cargo test` into the profile's
/// `examples` folder: a unit test has no `CARGO_BIN_EXE_` for an example.
/// The profile folder is an ancestor of the test binary, at a depth that
/// depends on Cargo's layout (`deps/`, or `build/<crate>/<hash>/out/`
/// since Cargo 1.100).
fn probe_program() -> PathBuf {
    let me = std::env::current_exe().unwrap();
    let name = format!("probe{}", std::env::consts::EXE_SUFFIX);
    me.ancestors()
        .skip(1)
        .map(|folder| folder.join("examples").join(&name))
        .find(|program| program.is_file())
        .unwrap_or_else(|| {
            panic!(
                "examples/{name} is missing above {}: `cargo test` builds the examples, `--lib` alone does not",
                me.display()
            )
        })
}

/// The folder sessions start in: the temporary one, canonical — on Darwin it
/// is a symlink and the kernel reports the target.
fn temp() -> PathBuf {
    molf_platform::system::canonical(std::env::temp_dir()).expect("a temp dir")
}

/// Holders of the test's own, in a directory nobody else uses: a test that
/// adopts finds its own session, whatever id another test gave its.
///
/// One root per test binary, under `/tmp` whatever `TMPDIR` says — a socket
/// path is capped near 108 bytes — and a folder per call in it. The root is
/// left behind: a holder hung up at the end of a test is still on its way
/// out when the binary ends, and its socket goes with it.
fn hold() -> HoldPlace {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = ROOT.get_or_init(|| {
        let builder = tempfile::Builder::new().prefix("molf-h").to_owned();
        #[cfg(unix)]
        let made = builder.tempdir_in("/tmp");
        #[cfg(windows)]
        let made = builder.tempdir();
        made.expect("a holders' root").keep()
    });
    HoldPlace {
        exe: molf_hold::built_for_tests(),
        dir: root.join(NEXT.fetch_add(1, Ordering::Relaxed).to_string()),
        log: None,
        conpty: crate::pty::chosen_conpty(),
    }
}

/// The probe doing `steps`.
fn probe(steps: &[&str]) -> Launch {
    let mut launch = Launch::shell(temp(), hold());
    launch.program = probe_program().to_string_lossy().into_owned();
    launch.args = steps.iter().map(|step| step.to_string()).collect();
    launch
}

impl Probe {
    fn run(steps: &[&str]) -> Self {
        Self::spawn(probe(steps))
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
            assert!(Instant::now() < deadline, "the event never came; seen: {:?}\n{}", self.seen, self.screen());
            self.pump(Duration::from_millis(20));
        }
    }

    fn wait_exit(&mut self) -> Exit {
        match self.wait_event(|event| matches!(event, Event::Exited(_))) {
            Event::Exited(code) => code,
            _ => unreachable!(),
        }
    }

    #[cfg_attr(windows, allow(dead_code))]
    fn press(&self, key: &str, mods: u8) {
        self.session.input_key(&Key::press(key, mods)).expect("input");
    }
}

/// Plain text of a frame, for the assertions here.
fn frame_text(frame: &Frame) -> String {
    frame
        .rows
        .iter()
        .map(|row| row.iter().map(|span| span.text.as_str()).collect::<String>().trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

mod events {
    use super::*;

    /// A folder as each system's shells name it in OSC 7, and what it is.
    #[cfg(unix)]
    const PWD: (&str, &str) = ("file://localhost/tmp/x%20y", "/tmp/x y");
    #[cfg(windows)]
    const PWD: (&str, &str) = ("file://localhost/C:/x%20y", r"C:\x y");

    #[test]
    fn output_title_pwd_and_exit_arrive_as_events() {
        let mut probe = Probe::run(&["print", &format!("hi there\\n\\e]0;hello\\a\\e]7;{}\\a", PWD.0), "exit", "3"]);
        assert_eq!(probe.wait_exit(), Exit::Code(3));
        assert!(probe.seen.contains(&Event::Title("hello".into())), "{:?}", probe.seen);
        assert!(probe.seen.contains(&Event::Pwd(Some(PathBuf::from(PWD.1)))), "{:?}", probe.seen);
        assert_eq!(probe.seen.last(), Some(&Event::Exited(Exit::Code(3))));
        assert!(probe.screen().contains("hi there"), "{}", probe.screen());
        assert_eq!(probe.session.meta().title, "hello");
        assert_eq!(probe.session.cwd(), PathBuf::from(PWD.1));
        assert_eq!(probe.session.exit(), Some(Exit::Code(3)));
        assert!(!probe.session.is_alive());
    }

    #[test]
    fn a_clipboard_write_arrives_as_an_event() {
        // "copied" in base64, as opencode and tmux send it.
        let mut probe = Probe::run(&["print", "\\e]52;c;Y29waWVk\\a", "exit", "0"]);
        assert_eq!(probe.wait_exit(), Exit::Code(0));
        let copied = Event::Clipboard { clipboard: Clipboard::Standard, text: "copied".into() };
        assert!(probe.seen.contains(&copied), "{:?}", probe.seen);
    }

    /// A program gone before anyone looked is still a program that
    /// exited, with its code, exactly once.
    #[test]
    fn a_program_that_exits_at_once_still_reports_its_exit() {
        for round in 0..20 {
            let mut probe = Probe::run(&["exit", "0"]);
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
        let mut missing = probe(&[]);
        missing.program = temp().join("molf-no-such-folder").join("molf-test-program").to_string_lossy().into_owned();
        let error = Session::spawn(PtyId(1), missing, silent.clone()).err().expect("no program, no session");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);

        let mut nowhere = probe(&[]);
        nowhere.cwd = temp().join("molf-no-such-folder");
        assert!(Session::spawn(PtyId(1), nowhere, silent).is_err(), "a folder that cannot be entered");
    }

    /// The size the window gave is the size the program reads, at the start
    /// and after a resize.
    #[test]
    fn the_program_reads_the_size_it_was_given() {
        let mut launch = probe(&["size", "print", "ready>", "read-line", "size", "sleep", "30"]);
        launch.cols = 100;
        launch.rows = 30;
        let mut probe = Probe::spawn(launch);
        probe.wait_text("ready>");
        assert!(probe.screen().starts_with("30 100"), "{}", probe.screen());
        probe.session.resize(90, 20, CellPixels::NOMINAL);
        assert_eq!(probe.session.size(), Size::new(90, 20));
        probe.session.write(b"\r").unwrap();
        probe.wait_text("20 90");
        probe.session.kill();
    }

    /// The exit of the program ends the session even if something it started
    /// still holds the terminal: on Unix the kernel hangs the terminal
    /// up when the session's leader goes; on Windows the console is closed
    /// after the program's end.
    #[test]
    fn a_child_left_behind_does_not_hold_the_exit_back() {
        let mut probe = Probe::run(&["leave-child", "30", "exit", "7"]);
        let started = Instant::now();
        assert_eq!(probe.wait_exit(), Exit::Code(7));
        assert!(started.elapsed() < Duration::from_secs(5), "waited for the child: {:?}", started.elapsed());
    }

    /// What the workspace tests rely on: a program that prints nothing sends
    /// nothing until it is killed. If this fails, the pty thread is waking
    /// the interface for a reason worth knowing.
    #[test]
    fn a_silent_program_sends_no_events_until_killed() {
        let probe = Probe::run(&["sleep", "30"]);
        // A pseudoconsole paints its empty screen once as it starts, before
        // the program has said anything; what is checked there is that
        // nothing follows it.
        #[cfg(windows)]
        while probe.events.recv_timeout(Duration::from_millis(300)).is_ok() {}
        std::thread::sleep(Duration::from_millis(400));
        let early: Vec<Event> = probe.events.try_iter().collect();
        assert!(early.is_empty(), "events before anything happened: {early:?}");
        probe.session.kill();
        assert!(probe.events.recv_timeout(Duration::from_millis(500)).is_err(), "nothing after a kill");
        assert!(!probe.session.is_alive());
    }

    #[test]
    fn input_after_the_exit_is_refused() {
        let mut probe = Probe::run(&["exit", "0"]);
        probe.wait_exit();
        assert_eq!(probe.session.input_key(&Key::press("a", 0)), Err(InputError::Exited));
        assert_eq!(probe.session.paste(b"text"), Err(InputError::Exited));
    }
}

mod history {
    use super::*;

    #[test]
    fn the_viewport_moves_through_history() {
        let mut launch = probe(&["lines", "1", "200"]);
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
        let mut launch = probe(&[
            "lines",
            "1",
            "2500",
            "print",
            "The MARKER-xyz line\\n",
            "lines",
            "2501",
            "5000",
            "print",
            "marker-XYZ again\\n",
        ]);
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
        let mut launch = probe(&["print", &format!("before\\n{long}\\nafter\\n")]);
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
        session.resize(60, 24, CellPixels::NOMINAL);
        assert_eq!(
            session.read_text_at(revision, Pos { row: 0, col: 0 }, Pos { row: 1, col: 0 }),
            Err(ReadError::Stale)
        );
        let text = session.read_text(Pos { row: 0, col: 0 }, Pos { row: 4, col: 59 });
        assert_eq!(text, Some(format!("before\n{long}\nafter")), "and the line is still one line");
    }

    /// The theme on the engine is what the program is told of (OSC 4); the
    /// screen keeps the colour's number for each watcher to paint.
    #[test]
    fn the_theme_answers_the_program_and_leaves_the_screen_alone() {
        let mut palette = [Rgb::default(); 16];
        palette[2] = Rgb { r: 1, g: 2, b: 3 };
        let mut launch = probe(&["print", "\\e[32mgreen\\e[0m", "sleep", "5"]);
        launch.palette = Some(palette);
        let mut probe = Probe::spawn(launch);
        probe.wait_text("green");
        let colour = |session: &Session| {
            session.frame().rows[0].iter().find(|span| span.text.starts_with("green")).and_then(|span| span.fg)
        };
        assert_eq!(colour(&probe.session), Some(Colour::Ansi(2)));
        palette[2] = Rgb { r: 9, g: 8, b: 7 };
        probe.session.set_palette(palette);
        assert_eq!(colour(&probe.session), Some(Colour::Ansi(2)), "another theme is another watcher's business");
        probe.session.kill();
    }

    /// The colours the engine is told are what a program asking is
    /// answered with; the frame carries none of them.
    #[test]
    fn colours_set_on_the_engine_are_not_the_frames() {
        let mut probe = Probe::run(&["print", "ready\\n", "sleep", "5"]);
        probe.wait_text("ready");
        probe.session.set_colors(Rgb { r: 1, g: 2, b: 3 }, Rgb { r: 250, g: 251, b: 252 });
        let frame = probe.session.frame();
        assert_eq!((frame.fg, frame.bg), (None, None));
        probe.session.kill();
    }
}

/// A daemon gone and another come: the same program, the same
/// screen, and the new daemon's input and size reach it — on Windows
/// through the holder, which alone can write to and resize the console.
mod adoption {
    use super::*;

    /// The holder's socket — on Windows the marker that names its pipe.
    /// Its name is random and says nothing of the session; the test's
    /// directory is its own (`hold`), and the one holder in it is this
    /// session's.
    pub(super) fn socket_of(launch: &Launch) -> PathBuf {
        let found: Vec<PathBuf> = std::fs::read_dir(&launch.hold.dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| molf_hold::is_holder_name(path))
            .collect();
        match found.as_slice() {
            [one] => one.clone(),
            other => panic!("one holder expected in {}: {other:?}", launch.hold.dir.display()),
        }
    }

    pub(super) fn listener() -> (Listener, mpsc::Receiver<Event>) {
        let (tx, events) = mpsc::channel();
        (Arc::new(move |_, event| drop(tx.send(event))), events)
    }

    fn wait_screen(session: &Session, needle: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !frame_text(&session.frame()).contains(needle) {
            assert!(Instant::now() < deadline, "{needle:?} never appeared on:\n{}", frame_text(&session.frame()));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The first daemon's session, abandoned as a daemon that leaves for
    /// another does, and the next one's, adopted from the holder.
    fn hand_over(id: PtyId, steps: &[&str], until: &str) -> (Probe, Adopted) {
        let launch = probe(steps);
        let (tx, events) = mpsc::channel();
        let session =
            Session::spawn(id, launch.clone(), Arc::new(move |_, event| drop(tx.send(event)))).expect("spawn");
        let mut first = Probe { session, events, seen: Vec::new() };
        first.wait_text(until);
        let read = first.session.fed();
        first.session.abandon();
        let pending = Session::connect(&socket_of(&launch), PATIENCE).expect("the holder answers");
        assert_eq!(pending.id(), id.0);
        assert_eq!(pending.child(), first.session.child_id() as i32);
        let (listen, _) = listener();
        let adopted = Session::adopt(pending, id, &launch, read, listen).expect("adopted");
        (first, adopted)
    }

    #[test]
    fn an_adopted_session_shows_the_same_screen_row_for_row() {
        let steps = ["lines", "1", "200", "print", "\\e[31mred\\e[0m end", "sleep", "30"];
        let (first, adopted) = hand_over(PtyId(101), &steps, "red end");
        assert!(!adopted.history_lost);
        let deadline = Instant::now() + PATIENCE;
        while frame_text(&adopted.session.frame()) != first.screen() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(adopted.session.frame().rows, first.session.frame().rows);
        assert_eq!(adopted.session.scrollbar(), first.session.scrollbar());
        assert_eq!(adopted.session.child_id(), first.session.child_id());
        adopted.session.kill();
    }

    /// The new daemon types into the same program and resizes its terminal,
    /// and the program hears both.
    #[test]
    fn an_adopted_session_takes_input_and_a_new_size() {
        let steps = ["print", "ready>", "read-line", "size", "print", "got-it", "sleep", "30"];
        let (_first, adopted) = hand_over(PtyId(102), &steps, "ready>");
        adopted.session.resize(90, 20, CellPixels::NOMINAL);
        adopted.session.write(b"\r").unwrap();
        wait_screen(&adopted.session, "got-it");
        wait_screen(&adopted.session, "20 90");
        adopted.session.kill();
    }

    /// A snapshot this engine cannot read: a clean screen, a `Restored`
    /// mark without a time on its first row — words the viewer chooses, not
    /// text in the output — and the program alive.
    #[test]
    fn an_unreadable_snapshot_leaves_a_line_and_a_living_program() {
        let launch = probe(&["print", "before\\n", "print", "ready>", "read-line", "print", "after-go", "sleep", "30"]);
        let id = PtyId(104);
        let (listen, _events) = listener();
        let session = Session::spawn(id, launch.clone(), listen).unwrap();
        wait_screen(&session, "ready>");
        // A blob another engine wrote, covering everything so far.
        let fed = session.fed();
        let mut forged = vec![3u8];
        forged.extend(b"old");
        session.terminal.checkpoint_raw(fed, &forged);
        let child = session.child_id();
        session.abandon();
        let pending = Session::connect(&socket_of(&launch), PATIENCE).unwrap();
        let (listen, _) = listener();
        let adopted = Session::adopt(pending, id, &launch, fed, listen).unwrap();
        assert!(adopted.history_lost);
        let snapshot = adopted.session.frame_snapshot(0);
        assert_eq!(snapshot.marks, [(0, MarkKind::Restored { written: None })]);
        let screen = frame_text(&snapshot.frame);
        assert!(!screen.contains("before"), "{screen}");
        assert!(!screen.contains("restored"), "no words in the output: {screen}");
        assert_eq!(adopted.session.child_id(), child);
        adopted.session.write(b"\r").unwrap();
        wait_screen(&adopted.session, "after-go");
        adopted.session.kill();
    }

    /// A mark under the alternate screen — vim open over restored
    /// output — is kept by a capture for the disk and by a checkpoint, and
    /// a daemon that takes the session over while vim is still open puts
    /// it back on its row once vim is gone.
    #[test]
    fn a_mark_outlives_a_full_screen_program_and_a_takeover_under_it() {
        let mut launch =
            probe(&["print", "\\e[?1049hvim-frame", "read-line", "print", "\\e[?1049lback", "sleep", "30"]);
        let kind = MarkKind::Restored { written: Some(7) };
        launch.prelude =
            vec![Prelude::Text(b"one\r\ntwo\r\n".to_vec()), Prelude::Mark(kind), Prelude::Text(b"\r\n".to_vec())];
        let id = PtyId(106);
        let (listen, _events) = listener();
        let session = Session::spawn(id, launch.clone(), listen).unwrap();
        wait_screen(&session, "vim-frame");
        let (capture, kinds) = session.capture_output(100).expect("captured");
        assert_eq!(kinds, [kind]);
        let saved = capture.finish().unwrap();
        assert_eq!(saved.marks, [Some(2)], "on the blank line under two");
        assert!(saved.frame.is_some());

        session.checkpoint();
        let fed = session.fed();
        session.abandon();
        let pending = Session::connect(&socket_of(&launch), PATIENCE).unwrap();
        let (listen, _) = listener();
        let adopted = Session::adopt(pending, id, &launch, fed, listen).unwrap();
        assert!(!adopted.history_lost);
        assert_eq!(adopted.session.frame_snapshot(0).marks, [], "not on view under vim");
        adopted.session.write(b"\r").unwrap();
        wait_screen(&adopted.session, "back");
        assert_eq!(adopted.session.frame_snapshot(0).marks, [(2, kind)]);
        adopted.session.kill();
    }

    /// The program ended while no daemon listened: the next one hears the
    /// exit, with its code.
    #[test]
    fn an_exit_without_a_daemon_reaches_the_next() {
        let launch = probe(&["print", "bye>", "sleep", "1", "exit", "7"]);
        let id = PtyId(105);
        let (listen, _events) = listener();
        let session = Session::spawn(id, launch.clone(), listen).unwrap();
        session.abandon();
        std::thread::sleep(Duration::from_millis(2500));
        let pending = Session::connect(&socket_of(&launch), PATIENCE).unwrap();
        assert_eq!(pending.exit(), Some(Exit::Code(7)));
        pending.release();
    }
}
