//! The tray's process lives exactly as long as the daemon (TR2), and a bus
//! with no tray host is not an error (TR6): the test's own session bus has no
//! StatusNotifierWatcher, which is acceptance 7 of tray.md. `--status` and
//! `--stop` answer from the command line (TR8), and a stop closes the windows
//! (D105).

use live::{SOON, app::App, procs, wait_until};

#[test]
fn the_tray_comes_and_goes_with_the_daemon() {
    let mut app = App::launch();
    let daemons = app.daemons();
    assert_eq!(daemons.len(), 1, "daemons: {daemons:?}");
    let tray = wait_until("the tray's process", SOON, || app.trays().first().copied());
    // The worker starts it, under the master (D308).
    let workers = app.workers();
    assert_eq!(workers.len(), 1, "workers: {workers:?}");
    assert_eq!(procs::parent_of(tray), Some(workers[0]), "the daemon's worker started it");
    assert_eq!(procs::parent_of(workers[0]), Some(daemons[0]), "under the master");
    assert_eq!(app.windows_processes(), vec![app.pid()], "the tray is not a window process");

    let log = || std::fs::read_to_string(app.dirs.daemon_log()).unwrap_or_default();
    wait_until("the warning about the missing host", SOON, || log().contains("no StatusNotifierWatcher").then_some(()));
    assert_eq!(log().matches("no StatusNotifierWatcher").count(), 1, "said once:\n{}", log());

    let status = app.run_molf(&["--status"]);
    assert!(status.success(), "--status: {:?}\n{}", status.status, status.stderr);
    assert!(status.stdout.contains("The daemon is running with 1 session."), "{}", status.stdout);

    let stop = app.run_molf(&["--stop"]);
    assert!(stop.success(), "--stop: {:?}\n{}", stop.status, stop.stderr);
    assert!(stop.stdout.contains("The daemon has stopped."), "{}", stop.stdout);
    // `--stop` returns once the daemon is gone; the tray follows its socket,
    // and the window closes with the daemon it showed (D105).
    assert!(app.daemons().is_empty(), "no daemon after --stop returned");
    wait_until("the tray to leave with the daemon", SOON, || app.trays().is_empty().then_some(()));
    let window = app.wait_window_exit(SOON);
    assert!(window.success(), "the window process leaves with {window:?}");

    let status = app.run_molf(&["--status"]);
    assert_eq!(status.status.and_then(|s| s.code()), Some(1), "not running is 1");
    assert!(status.stdout.contains("The daemon is not running."), "{}", status.stdout);
}
