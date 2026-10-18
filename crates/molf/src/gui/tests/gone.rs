//! A host taken out of the window while something still names it: a
//! dialog or a sheet opened about it, a click on its port on its way to
//! the shell. Each was drawn or carried out with the host's name, home or
//! link read by its number — a panic in a frame, which on macOS is the
//! window's abort.

use super::*;
use crate::gui::table::HostId;

/// Another host, as the settings window's "Remove" takes it out.
fn remove(cx: &mut TestAppContext, host: HostId) {
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.remove_host(host, cx)));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).hosts()), vec![0], "taken out");
}

#[gpui_kit::test]
fn a_worktree_s_removal_dialog_outlives_its_host(cx: &mut TestAppContext) {
    let (devbox, window) = with_devbox(cx);
    VisualTestContext::from_window(window, cx)
        .update(|window, cx| crate::gui::worktrees::remove::open(devbox, PathBuf::from("/srv/app-fix"), window, cx));
    cx.run_until_parked();
    assert!(has(cx, window, "worktree-remove"));
    remove(cx, devbox);
    assert!(has(cx, window, "worktree-remove"), "drawn on, its folder as it was named");
}

#[gpui_kit::test]
fn the_new_worktree_sheet_outlives_its_project_s_host(cx: &mut TestAppContext) {
    let settings = r#"{
      "hosts": ["devbox"],
      "projects": [ { "name": "site", "host": "devbox", "path": "/srv/site" } ]
    }"#;
    launch_with_settings(cx, Daemon::default(), Some(settings));
    let devbox = Others::get(cx, "devbox");
    *devbox.0.machine.borrow_mut() = Some(crate::gui::host::driver::unknown("devbox"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    let window = cx.windows()[0];
    cx.simulate_keystrokes(window, "ctrl-alt-n");
    cx.run_until_parked();
    assert!(has(cx, window, "worktree-sheet") && dialog_open(cx, window));
    remove(cx, 1);
    assert!(has(cx, window, "worktree-sheet"), "drawn on about a project of no host");
}

/// A click on a port reaches the shell a moment later (`shell::later`):
/// its host may be gone by then, its forwards with it.
#[gpui_kit::test]
fn a_port_of_a_host_gone_opens_nothing(cx: &mut TestAppContext) {
    let (devbox, _) = with_devbox(cx);
    remove(cx, devbox);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.open_port(devbox, 3000, cx);
            shell.stop_forward(devbox, 3000, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(cx.opened_url(), None);
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).forwarding(devbox, 3000)), None);
}
