//! A session's ports on its row (D330, D331): this machine's open in the
//! browser at once; another host's are forwarded over its `ssh` first —
//! to the same port here when it is free — and asked again when the link
//! comes back, and let go of when stopped or no longer listened on.

use std::time::Duration;

use super::*;
use crate::gui::{ports::Forwarding, table::HostId};

/// News from `host`'s daemon about one of its sessions.
fn change_on(cx: &mut TestAppContext, host: HostId, session: u64, edit: impl FnOnce(&mut SessionInfo)) {
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let mut info = shell.session(SessionId::new(host, session)).expect("the session exists").clone();
            edit(&mut info);
            shell.on_update(host, Update::SessionChanged { session: info }, cx);
        })
    });
    cx.run_until_parked();
}

/// The window wide enough for a row to show its ports: at the test
/// window's size the list is narrow, and a port with no room on the row's
/// line is left out whole (D430).
fn wide(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.simulate_window_resize(window, gpui_kit::size(px(1600.), px(900.)));
    cx.run_until_parked();
}

/// A session on devbox, its window's terminal, listening on `ports`.
fn devbox_listening(cx: &mut TestAppContext, ports: &[u16]) -> (HostId, AnyWindowHandle, Daemon) {
    let (host, window) = with_devbox(cx);
    wide(cx, window);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            // The machine's own ports are not the test's to look at.
            shell.ports_free = Rc::new(|port| port != 3000);
            let here = shell.model().windows()[0].id;
            shell.spawn_at(host, PathBuf::from("/srv/app"), Place::Window(here), cx);
        })
    });
    cx.run_until_parked();
    let ports = ports.to_vec();
    change_on(cx, host, 1, move |info| info.ports = Some(Box::new(ports)));
    (host, window, Others::get(cx, "devbox"))
}

fn forwards(daemon: &Daemon) -> Vec<(u16, u16, bool)> {
    daemon.0.forwards.lock().unwrap().clone()
}

fn forwarding(cx: &mut TestAppContext, host: HostId, port: u16) -> Option<Forwarding> {
    cx.update(|cx| shell::shell(cx).read(cx).forwarding(host, port))
}

#[gpui_kit::test]
fn a_port_of_this_machine_opens_in_the_browser(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    wide(cx, window);
    change(cx, 1, |info| info.ports = Some(Box::new(vec![5173, 3000])));
    assert!(has(cx, window, "port-1-3000") && has(cx, window, "port-1-5173"), "on the row, lowest first");
    press(cx, window, "port-1-3000");
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:3000"));
    assert!(forwards(&daemon).is_empty(), "nothing to forward from this machine");
}

#[gpui_kit::test]
fn another_host_s_port_is_forwarded_then_opened(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening(cx, &[3000, 5173]);
    press(cx, window, "port-1-1-5173");
    assert_eq!(forwards(&devbox), [(5173, 5173, false)], "the same port here, being free");
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)));
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:5173"));

    press(cx, window, "port-1-1-3000");
    assert_eq!(forwards(&devbox)[1], (3001, 3000, false), "3000 is taken here: the next one");
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:3001"));
    press(cx, window, "port-1-1-3000");
    assert_eq!(forwards(&devbox).len(), 2, "a second click opens the forward it has");

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.stop_forward(host, 3000, cx)));
    cx.run_until_parked();
    assert_eq!(forwards(&devbox)[2], (3001, 3000, true), "stopped: the same forward, cancelled");
    assert_eq!(forwarding(cx, host, 3000), None);
}

#[gpui_kit::test]
fn a_refused_forward_is_said_and_forgotten(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening(cx, &[8080]);
    *devbox.0.refuse_forward.borrow_mut() = Some("mux_client_forward: forwarding request failed".into());
    press(cx, window, "port-1-1-8080");
    assert_eq!(forwarding(cx, host, 8080), None);
    assert_eq!(cx.opened_url(), None, "no browser at a port that is not there");
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert!(said.last().is_some_and(|s| s.contains("8080") && s.contains("forwarding request failed")), "{said:?}");
}

#[gpui_kit::test]
fn forwards_come_back_with_the_link_and_go_with_the_port(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening(cx, &[5173]);
    press(cx, window, "port-1-1-5173");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(host, false, cx)));
    cx.run_until_parked();
    assert_eq!(forwards(&devbox).last(), Some(&(5173, 5173, false)), "asked again of the link come back");
    let asked = forwards(&devbox).len();

    change_on(cx, host, 1, |info| info.ports = None);
    cx.executor().advance_clock(Duration::from_secs(30));
    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![5173])));
    cx.executor().advance_clock(Duration::from_secs(40));
    cx.run_until_parked();
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)), "a server restarted keeps its forward");

    change_on(cx, host, 1, |info| info.ports = None);
    cx.executor().advance_clock(Duration::from_secs(61));
    cx.run_until_parked();
    assert_eq!(forwarding(cx, host, 5173), None, "a minute without it, and it goes");
    assert_eq!(forwards(&devbox)[asked..], [(5173, 5173, true)]);
}

#[gpui_kit::test]
fn with_auto_a_port_is_forwarded_as_it_appears(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"], "ports": { "auto": true } }"#));
    let devbox = Others::get(cx, "devbox");
    *devbox.0.machine.borrow_mut() = Some(super::super::host::driver::unknown("devbox"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.ports_free = Rc::new(|_| true);
            let here = shell.model().windows()[0].id;
            shell.spawn_at(1, PathBuf::from("/srv/app"), Place::Window(here), cx);
        })
    });
    cx.run_until_parked();
    change_on(cx, 1, 1, |info| info.ports = Some(Box::new(vec![4321])));
    assert_eq!(forwards(&devbox), [(4321, 4321, false)]);
    assert_eq!(cx.opened_url(), None, "the browser still waits for a click");
}

/// D425, D430: under the pointer a row's buttons lie over the end of its
/// one line; its ports stand clear of them and of the fade before them, so
/// a click on a port of a session open in another window opens the port
/// and brings nothing here.
#[gpui_kit::test]
fn a_port_stays_clear_of_the_row_s_buttons(cx: &mut TestAppContext) {
    let window = start(cx, 2);
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    cx.run_until_parked();
    change(cx, 2, |info| info.ports = Some(Box::new(vec![3000, 5173])));
    change(cx, 1, |info| info.ports = Some(Box::new(vec![8080])));
    let fade = px(crate::gui::look::FADE);
    let mut vcx = VisualTestContext::from_window(window, cx);
    let mut last = None;
    let rows = [("session-2", "bring-2", "port-2", &[3000, 5173][..]), ("session-1", "stop-1", "port-1", &[8080])];
    for (row, button, chips, ports) in rows {
        let at = center(&mut vcx, row);
        vcx.simulate_mouse_move(at, None, Modifiers::default());
        vcx.run_until_parked();
        let row = vcx.debug_bounds(row).unwrap();
        let button = vcx.debug_bounds(button).expect("the row's buttons, under the pointer");
        let shown: Vec<_> = ports
            .iter()
            .map(|port| leak(format!("{chips}-{port}")))
            .filter(|port| vcx.debug_bounds(port).is_some_and(|chip| chip.top() < row.bottom()))
            .collect();
        assert!(!shown.is_empty(), "a port on the line: {row:?}");
        for port in &shown {
            let chip = vcx.debug_bounds(port).unwrap();
            assert!(chip.right() <= button.left() - fade, "clear of the buttons: {chip:?}, {button:?}");
        }
        last = last.or(shown.last().copied());
    }
    // The last port of the session in the other window, nearest Bring here.
    let row = center(&mut vcx, "session-2");
    vcx.simulate_mouse_move(row, None, Modifiers::default());
    let port = last.unwrap();
    let at = center(&mut vcx, port);
    vcx.simulate_mouse_move(at, None, Modifiers::default());
    vcx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    let opened = format!("http://localhost:{}", port.rsplit('-').next().unwrap());
    assert_eq!(cx.opened_url(), Some(opened), "the port, opened");
    assert_eq!(model(cx).windows().len(), 2, "and the session where it was");
}
