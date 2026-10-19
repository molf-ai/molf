//! A session's ports on its row (D330, D331, D447): this machine's open in
//! the browser at once; another host's are forwarded over its `ssh` as they
//! appear — to the same port here when it is free — or, with `ports.auto`
//! off, at the first click; asked again when the link comes back, and let
//! go of when stopped or no longer listened on. The × that takes the
//! arrow's place under the pointer stops the server (D432).

use std::time::Duration;

use super::*;
use crate::gui::{
    ports::{AUTO_CAP, Forwarding, chip_label},
    table::HostId,
};

/// A window with devbox beside this machine, settings otherwise as shipped.
const DEVBOX: &str = r#"{ "hosts": ["devbox"] }"#;

/// The same with `ports.auto` off: another host's port waits for a click.
const BY_CLICK: &str = r#"{ "hosts": ["devbox"], "ports": { "auto": false } }"#;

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
/// line is left out whole (D433).
fn wide(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.simulate_window_resize(window, gpui_kit::size(px(1600.), px(900.)));
    cx.run_until_parked();
}

/// A session on devbox, its window's terminal, listening on `ports`.
fn devbox_listening(cx: &mut TestAppContext, ports: &[u16]) -> (HostId, AnyWindowHandle, Daemon) {
    devbox_listening_in(cx, DEVBOX, ports)
}

/// [`devbox_listening`] with this `settings.json`.
fn devbox_listening_in(cx: &mut TestAppContext, settings: &str, ports: &[u16]) -> (HostId, AnyWindowHandle, Daemon) {
    let (host, window) = with_devbox_in(cx, settings);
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

/// The problems said so far, last last.
fn said(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| shell::shell(cx).read(cx).said.clone())
}

/// What "Stop forwarding N" in the row's menu does.
fn stop_forwarding(cx: &mut TestAppContext, host: HostId, port: u16) {
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.stop_forward(host, port, cx)));
    cx.run_until_parked();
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
    assert!(forwards(&daemon).is_empty(), "nothing to forward from this machine, on its own (D447) or by the click");
}

/// D432: under the pointer a chip's arrow gives its box to a ×, nothing of
/// the chip moving; the × asks the session's host to stop the server and
/// opens no browser, and the chip goes with the port. A click on the number
/// still opens the browser.
#[gpui_kit::test]
fn the_cross_on_a_port_stops_its_server_in_the_arrow_s_place(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let listening = || Some(Box::new(vec![3000, 5173]));
    for info in daemon.0.sessions.borrow_mut().iter_mut().filter(|info| info.id.0 == 1) {
        info.ports = listening();
    }
    change(cx, 1, |info| info.ports = listening());
    let away = point(px(1.), px(1.));
    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_mouse_move(away, None, Modifiers::default());
    vcx.run_until_parked();
    let chip = vcx.debug_bounds("port-1-3000").expect("the chip");
    let glyph = vcx.debug_bounds("port-glyph-1-3000").expect("the arrow's box");
    assert!(vcx.debug_bounds("port-stop-1-3000").is_none(), "no × at rest");

    vcx.simulate_mouse_move(chip.center(), None, Modifiers::default());
    vcx.run_until_parked();
    let stop = vcx.debug_bounds("port-stop-1-3000").expect("the × under the pointer");
    assert_eq!(stop, glyph, "in the arrow's own box");
    assert_eq!(vcx.debug_bounds("port-1-3000"), Some(chip), "the chip neither grew nor moved");
    assert_eq!(vcx.debug_bounds("port-glyph-1-3000"), Some(glyph));
    assert!(vcx.debug_bounds("port-stop-1-5173").is_none(), "only the chip under the pointer");

    vcx.simulate_mouse_move(stop.center(), None, Modifiers::default());
    vcx.simulate_click(stop.center(), Modifiers::default());
    cx.run_until_parked();
    let asked = daemon
        .0
        .calls
        .borrow()
        .iter()
        .any(|call| matches!(call, Call::StopPort { session: molf_proto::SessionId(1), port: 3000 }));
    assert!(asked, "the host is asked to stop it");
    assert_eq!(cx.opened_url(), None, "no browser");
    assert!(!has(cx, window, "port-1-3000"), "the chip goes with the port");
    assert!(has(cx, window, "session-1"), "the session stays");

    press(cx, window, "port-1-5173");
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:5173"), "the number still opens the browser");
    let stops = daemon.0.calls.borrow().iter().filter(|call| matches!(call, Call::StopPort { .. })).count();
    assert_eq!(stops, 1);
}

/// D432: what stopped nothing is said with the port — nothing listening any
/// more as news, the session's own program as a problem that stays — and
/// the chip stays as the host has it.
#[gpui_kit::test]
fn a_port_that_could_not_be_stopped_is_said(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    change(cx, 1, |info| info.ports = Some(Box::new(vec![8000])));
    let stop = |cx: &mut TestAppContext, port| {
        cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.stop_port(SessionId::new(0, 1), port, cx)));
        cx.run_until_parked();
    };
    stop(cx, 4000);
    let informed = cx.update(|cx| shell::shell(cx).read(cx).informed.clone());
    assert_eq!(informed.last(), Some(&crate::t!("port-stop-not-listening", port = "4000")));

    *daemon.0.refuse_stop.borrow_mut() = Some(molf_proto::PortFailure::OwnProcess);
    stop(cx, 8000);
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert_eq!(said.last(), Some(&crate::t!("port-stop-own", port = "8000")));
    assert!(has(cx, window, "port-1-8000"), "the chip stays");
    assert_eq!(
        crate::errors::describe_port(
            &molf_proto::PortFailure::Signal { message: "Operation not permitted".into() },
            80,
            None
        ),
        crate::t!("port-stop-refused", port = "80", detail = "Operation not permitted"),
        "the system's words, quoted"
    );
}

/// D432: a port of another host forwarded here is let go of here once its
/// server there is stopped; started again, it is forwarded again (D447) —
/// the × holds nothing back.
#[gpui_kit::test]
fn a_stopped_port_s_forward_goes_with_it(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening(cx, &[5173]);
    for info in devbox.0.sessions.borrow_mut().iter_mut() {
        info.ports = Some(Box::new(vec![5173]));
    }
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)), "forwarded as it appeared");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.stop_port(SessionId::new(host, 1), 5173, cx)));
    cx.run_until_parked();
    let asked = devbox.0.calls.borrow().iter().any(|call| matches!(call, Call::StopPort { port: 5173, .. }));
    assert!(asked, "asked of the host the server runs on");
    assert_eq!(forwarding(cx, host, 5173), None);
    assert_eq!(forwards(&devbox).last(), Some(&(5173, 5173, true)), "the forward cancelled");
    assert!(!has(cx, window, "port-1-1-5173"));

    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![5173])));
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)), "the server back, and its forward");
}

/// D435: with two hosts in the window, what another host's daemon would
/// not stop is said with that host's name.
#[gpui_kit::test]
fn another_host_s_refusal_names_the_host(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening(cx, &[5173]);
    *devbox.0.refuse_stop.borrow_mut() = Some(molf_proto::PortFailure::Survived);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.stop_port(SessionId::new(host, 1), 5173, cx)));
    cx.run_until_parked();
    let said = cx.update(|cx| shell::shell(cx).read(cx).said.clone());
    assert_eq!(said.last(), Some(&crate::t!("port-stop-survived-on", port = "5173", host = "devbox")));
    assert!(has(cx, window, "port-1-1-5173"), "the chip stays");
}

/// D447: a session on another host that starts listening has its port
/// forwarded here without a click — once, whatever the windows — and the
/// click opens the browser at it.
#[gpui_kit::test]
fn another_host_s_port_is_forwarded_as_it_appears(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening(cx, &[5173]);
    assert_eq!(forwards(&devbox), [(5173, 5173, false)], "no click: the same port here, being free");
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)));
    assert_eq!(cx.opened_url(), None, "the browser waits for a click");

    cx.simulate_keystrokes(window, "ctrl-shift-n");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![5173])));
    assert_eq!(forwards(&devbox).len(), 1, "one forward for every window");

    press(cx, window, "port-1-1-5173");
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:5173"));
    assert_eq!(forwards(&devbox).len(), 1, "the click opens the forward there is");
}

/// D447: a port taken here is forwarded to the next free one, and the
/// chip's tooltip says which; one on its own number says only that.
#[gpui_kit::test]
fn a_port_taken_here_is_forwarded_to_another_and_the_chip_says_so(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening(cx, &[3000, 5173]);
    let mut asked = forwards(&devbox);
    asked.sort_unstable();
    let next = [(3000, 3000, true), (3001, 3000, false), (5173, 5173, false)];
    assert_eq!(asked, next, "3000 is taken here, and not by a forward the master let go of: the next one");
    let moved = forwarding(cx, host, 3000);
    assert_eq!(moved, Some(Forwarding::Open(3001)));
    assert_eq!(chip_label(false, 3000, moved), crate::t!("port-forwarded-elsewhere", port = "3000", local = "3001"));
    let same = forwarding(cx, host, 5173);
    assert_eq!(chip_label(false, 5173, same), crate::t!("port-forwarded", local = "5173"));
    press(cx, window, "port-1-1-3000");
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:3001"));
}

/// D447: a port held here by its own forward an earlier run left on the
/// master — flof killed, the master kept by a browser tab's connection — is
/// cancelled there first and forwarded to its own number again, not to the
/// next one.
#[gpui_kit::test]
fn a_port_an_earlier_run_left_forwarded_is_taken_back(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening(cx, &[]);
    let asked = devbox.0.forwards.clone();
    // 3100 answers here until the master is asked to cancel 3100:localhost:3100.
    let left = move |port| port == 3100 && !asked.lock().unwrap().contains(&(3100, 3100, true));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, _| shell.ports_free = Rc::new(move |port| !left(port))));
    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![3100])));
    assert_eq!(forwards(&devbox), [(3100, 3100, true), (3100, 3100, false)], "cancelled first, then made again");
    assert_eq!(forwarding(cx, host, 3100), Some(Forwarding::Open(3100)), "on its own number");
    press(cx, window, "port-1-1-3100");
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:3100"));
}

/// D447: a host taken out of the window cancels its forwards on its master,
/// which outlives the link and would hold the ports here.
#[gpui_kit::test]
fn a_host_taken_out_lets_go_of_its_forwards(cx: &mut TestAppContext) {
    let (host, _, devbox) = devbox_listening(cx, &[5173, 8080]);
    assert_eq!(forwards(&devbox).len(), 2);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.remove_host(host, cx)));
    cx.run_until_parked();
    let mut asked = forwards(&devbox)[2..].to_vec();
    asked.sort_unstable();
    assert_eq!(asked, [(5173, 5173, true), (8080, 8080, true)], "each one cancelled");
    assert_eq!(forwarding(cx, host, 5173), None);
}

/// D447: the window process ending cancels every forward before it goes —
/// its threads would not outlive it — and forwards nothing after.
#[gpui_kit::test]
fn quitting_lets_go_of_every_forward(cx: &mut TestAppContext) {
    let (host, _, devbox) = devbox_listening(cx, &[5173, 8080]);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.quit(cx)));
    let mut asked = forwards(&devbox)[2..].to_vec();
    asked.sort_unstable();
    assert_eq!(asked, [(5173, 5173, true), (8080, 8080, true)], "cancelled before the quit returned");
    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![5173, 8080, 9000])));
    assert_eq!(forwards(&devbox).len(), 4, "nothing forwarded while it quits");
}

/// `ports.auto` off: nothing is forwarded before a click (D331).
#[gpui_kit::test]
fn with_auto_off_a_port_waits_for_a_click(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening_in(cx, BY_CLICK, &[3000, 5173]);
    assert!(forwards(&devbox).is_empty(), "nothing before a click");
    assert_eq!(forwarding(cx, host, 5173), None);
    assert_eq!(chip_label(false, 5173, None), crate::t!("port-forward-open", port = "5173"));
    press(cx, window, "port-1-1-5173");
    assert_eq!(forwards(&devbox), [(5173, 5173, false)], "the same port here, being free");
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)));
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:5173"));

    press(cx, window, "port-1-1-3000");
    assert_eq!(forwards(&devbox)[1..], [(3000, 3000, true), (3001, 3000, false)], "3000 is taken here: the next one");
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:3001"));
    press(cx, window, "port-1-1-3000");
    assert_eq!(forwards(&devbox).len(), 3, "a second click opens the forward it has");

    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.stop_forward(host, 3000, cx)));
    cx.run_until_parked();
    assert_eq!(forwards(&devbox)[3], (3001, 3000, true), "stopped: the same forward, cancelled");
    assert_eq!(forwarding(cx, host, 3000), None);
}

#[gpui_kit::test]
fn a_refused_forward_is_said_and_forgotten(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening_in(cx, BY_CLICK, &[8080]);
    *devbox.0.refuse_forward.borrow_mut() = Some("mux_client_forward: forwarding request failed".into());
    press(cx, window, "port-1-1-8080");
    assert_eq!(forwarding(cx, host, 8080), None);
    assert_eq!(cx.opened_url(), None, "no browser at a port that is not there");
    let told = said(cx);
    assert!(told.last().is_some_and(|s| s.contains("8080") && s.contains("forwarding request failed")), "{told:?}");
}

/// A forward made as its port appeared is asked again of the link come
/// back, outlives a server restarted, goes a minute after the port did, and
/// is made again as the port comes back (D331, D447).
#[gpui_kit::test]
fn forwards_come_back_with_the_link_and_go_with_the_port(cx: &mut TestAppContext) {
    let (host, _, devbox) = devbox_listening(cx, &[5173]);
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)));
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

    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![5173])));
    assert_eq!(forwards(&devbox)[asked + 1..], [(5173, 5173, false)], "back, and forwarded on its own");
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)));
}

/// D447: "Stop forwarding" holds while the server is there — the host's
/// next change does not undo it — and a click still forwards; gone and
/// back, the port is forwarded on its own again.
#[gpui_kit::test]
fn a_port_stopped_by_hand_is_not_forwarded_again_while_it_stays(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening(cx, &[5173]);
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)));
    stop_forwarding(cx, host, 5173);
    assert_eq!(forwards(&devbox), [(5173, 5173, false), (5173, 5173, true)]);

    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![5173, 8080])));
    assert_eq!(forwarding(cx, host, 5173), None, "not made again while the server is there");
    assert_eq!(forwarding(cx, host, 8080), Some(Forwarding::Open(8080)), "a new port is");

    press(cx, window, "port-1-1-5173");
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)), "a click forwards it");
    assert_eq!(cx.opened_url().as_deref(), Some("http://localhost:5173"));

    stop_forwarding(cx, host, 5173);
    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![8080])));
    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![5173, 8080])));
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)), "gone and back: forwarded again");
}

/// D447: a forward stopped while `ssh` is still asked for it is cancelled
/// once made, whichever reached the master first: nothing is left holding
/// the port here.
#[gpui_kit::test]
fn a_forward_stopped_while_asked_is_cancelled_once_made(cx: &mut TestAppContext) {
    let (host, _, devbox) = devbox_listening(cx, &[]);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let mut info = shell.session(SessionId::new(host, 1)).expect("the session").clone();
            info.ports = Some(Box::new(vec![5173]));
            shell.on_update(host, Update::SessionChanged { session: info }, cx);
            assert_eq!(shell.forwarding(host, 5173), Some(Forwarding::Opening));
            shell.stop_forward(host, 5173, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(forwarding(cx, host, 5173), None);
    let asked = forwards(&devbox);
    assert!(asked.contains(&(5173, 5173, false)), "{asked:?}");
    assert_eq!(asked.last(), Some(&(5173, 5173, true)), "the last word is a cancel: {asked:?}");
}

/// D447: a port that could not be forwarded on its own is said once; the
/// host's next change does not ask again, a click does, and so does the
/// port gone and back.
#[gpui_kit::test]
fn a_refused_forward_on_its_own_is_said_once(cx: &mut TestAppContext) {
    let (host, window, devbox) = devbox_listening(cx, &[]);
    *devbox.0.refuse_forward.borrow_mut() = Some("mux_client_forward: forwarding request failed".into());
    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![8080])));
    assert_eq!(forwards(&devbox), [(8080, 8080, false)]);
    assert_eq!(forwarding(cx, host, 8080), None);
    let told = said(cx);
    assert!(told.last().is_some_and(|s| s.contains("8080") && s.contains("forwarding request failed")), "{told:?}");

    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![8080])));
    assert_eq!(forwards(&devbox).len(), 1, "not asked again at the host's next change");
    assert_eq!(said(cx).len(), told.len(), "nor said again");

    press(cx, window, "port-1-1-8080");
    assert_eq!(forwards(&devbox).len(), 2, "a click asks again");

    change_on(cx, host, 1, |info| info.ports = None);
    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![8080])));
    assert_eq!(forwards(&devbox).len(), 3, "gone and back: asked again on its own");
}

/// D447: no more than the cap of one host's ports are forwarded on their
/// own, the lowest; a click forwards one past it, and a forward that goes
/// leaves its room to a port waiting.
#[gpui_kit::test]
fn at_most_the_cap_of_a_host_s_ports_are_forwarded_on_their_own(cx: &mut TestAppContext) {
    let ports: Vec<u16> = (4000..).take(AUTO_CAP + 5).collect();
    let (host, _, devbox) = devbox_listening(cx, &ports);
    let made = |devbox: &Daemon| {
        let mut made: Vec<u16> = forwards(devbox).iter().filter(|(_, _, cancel)| !cancel).map(|f| f.1).collect();
        made.sort_unstable();
        made
    };
    assert_eq!(made(&devbox), ports[..AUTO_CAP], "the lowest, up to the cap");
    let past = ports[AUTO_CAP];
    assert_eq!(forwarding(cx, host, past), None);

    let last = *ports.last().unwrap();
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.open_port(host, last, cx)));
    cx.run_until_parked();
    assert_eq!(forwarding(cx, host, last), Some(Forwarding::Open(last)), "a click is not capped");

    let fewer: Vec<u16> = ports[1..].to_vec();
    change_on(cx, host, 1, move |info| info.ports = Some(Box::new(fewer)));
    assert_eq!(forwarding(cx, host, past), None, "the room is the gone port's for its minute");
    cx.executor().advance_clock(Duration::from_secs(61));
    cx.run_until_parked();
    assert_eq!(forwarding(cx, host, ports[0]), None);
    assert_eq!(forwarding(cx, host, past), Some(Forwarding::Open(past)), "the next one waiting takes it");
}

/// D447: `ports.auto`, off on the Terminal page, lets go of what it
/// forwarded and was not clicked since; a port then waits for a click.
/// On again, every listed port is forwarded at once.
#[gpui_kit::test]
fn turning_auto_forward_off_lets_go_of_what_it_made(cx: &mut TestAppContext) {
    let (host, window, _) = devbox_listening(cx, &[5173, 8080]);
    press(cx, window, "port-1-1-8080");
    let settings = open_settings(cx, window, "nav-terminal");
    // Tall enough that the row is on view, not scrolled below.
    cx.simulate_window_resize(settings, gpui_kit::size(px(1000.), px(2400.)));
    press(cx, settings, "ports-auto");
    assert!(!cx.update(|cx| shell::shell(cx).read(cx).settings().ports.auto), "written off");
    assert_eq!(forwarding(cx, host, 5173), None, "made on its own: gone with the setting");
    assert_eq!(forwarding(cx, host, 8080), Some(Forwarding::Open(8080)), "clicked: in use, kept");
    change_on(cx, host, 1, |info| info.ports = Some(Box::new(vec![5173, 8080, 9000])));
    assert_eq!(forwarding(cx, host, 9000), None, "off: a new port waits for a click");

    press(cx, settings, "ports-auto");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings().ports.auto), "written on");
    assert_eq!(forwarding(cx, host, 5173), Some(Forwarding::Open(5173)), "on: forwarded at once");
    assert_eq!(forwarding(cx, host, 9000), Some(Forwarding::Open(9000)));
}

/// D425, D433: under the pointer a row's buttons lie over the end of its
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
