//! The tray's feed and its clicks (spec/tray.md TR9, TR11; D411, D412).

use molf_proto::{AgentInfo, AgentState, InWindow, TrayFeed};

use super::*;
use crate::gui::table::LOCAL;

/// Every feed the daemon was given, in order.
fn feeds(daemon: &Daemon) -> Vec<TrayFeed> {
    daemon
        .0
        .calls
        .borrow()
        .iter()
        .filter_map(|call| match call {
            Call::FeedTray(feed) => Some(feed.clone()),
            _ => None,
        })
        .collect()
}

/// `host`'s daemon says session `id`'s agent is now in `state`.
fn agent(cx: &mut TestAppContext, host: u16, id: u64, state: AgentState) {
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let mut info = shell.session(SessionId::new(host, id)).expect("the session exists").clone();
            info.agent = Some(AgentInfo { background: 0, name: "claude".into(), state, what: None, seen: false });
            shell.on_update(host, Update::SessionChanged { session: info }, cx);
        })
    });
    cx.run_until_parked();
}

/// A window with this machine and devbox, a project of the person's at
/// `/app`, and the daemon here kept by the test.
fn with_devbox_and_app(cx: &mut TestAppContext) -> (Daemon, Daemon) {
    let here = Daemon::default();
    let settings = r#"{ "hosts": ["devbox"], "projects": [{ "name": "app", "path": "/app" }] }"#;
    launch_with_settings(cx, here.clone(), Some(settings));
    let devbox = Others::get(cx, "devbox");
    *devbox.0.machine.borrow_mut() = Some(crate::gui::host::driver::unknown("devbox"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.retry_host(1, false, cx)));
    cx.run_until_parked();
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            let window = shell.model().windows()[0].id;
            shell.spawn_at(LOCAL, PathBuf::from("/app/src"), Place::Window(window), cx);
            shell.spawn_at(1, PathBuf::from("/srv"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    (here, devbox)
}

/// D411: this machine's daemon is handed what the tray cannot ask it —
/// the project each of its agents is under, and every other host with
/// its agents — and handed it again only when that is different. The
/// other host's daemon is handed nothing.
#[gpui_kit::test]
fn the_tray_is_fed_the_projects_and_the_other_hosts(cx: &mut TestAppContext) {
    let (here, devbox) = with_devbox_and_app(cx);
    agent(cx, LOCAL, 2, AgentState::Working);
    agent(cx, 1, 1, AgentState::Waiting);

    let feed = feeds(&here).pop().expect("a feed");
    assert_eq!(feed.window, Some(std::process::id()));
    assert_eq!(feed.here.len(), 1, "{feed:?}");
    assert_eq!((feed.here[0].session.0, feed.here[0].project.as_str()), (2, "app"));
    assert_eq!(feed.hosts.len(), 1);
    let far = &feed.hosts[0];
    assert_eq!((far.key.as_str(), far.name.as_str()), ("devbox", "devbox"));
    assert_eq!(far.agents.len(), 1, "{far:?}");
    assert_eq!((far.agents[0].session.0, far.agents[0].agent.state), (1, AgentState::Waiting));
    assert!(far.agents[0].since.is_some(), "the window saw it begin");
    assert!(feeds(&devbox).is_empty(), "the tray is this machine's");

    let sent = feeds(&here).len();
    change(cx, 1, |info| info.title = "vim".into());
    assert_eq!(feeds(&here).len(), sent, "nothing the tray shows changed");
    agent(cx, LOCAL, 2, AgentState::Waiting);
    assert_eq!(feeds(&here).len(), sent, "this daemon's own states are the daemon's to tell");
    agent(cx, 1, 1, AgentState::Done);
    assert_eq!(feeds(&here).len(), sent + 1, "another host's are the window's");
}

/// D412: a click in the tray, passed on by this machine's daemon, selects
/// the session's tab — another host's too — and a click on a session the
/// window has not heard of yet waits for its list; the settings open; the
/// same news from another host's daemon is not this window's to take.
#[gpui_kit::test]
fn a_click_in_the_tray_brings_the_session_forward(cx: &mut TestAppContext) {
    let (_here, devbox) = with_devbox_and_app(cx);
    let front = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            let shell = shell::shell(cx);
            let model = shell.read(cx).model().clone();
            model.selected_session(model.active_window())
        })
    };
    let show = |cx: &mut TestAppContext, host: u16, what: InWindow| {
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| shell.on_update(host, Update::ShowInWindow { what }, cx))
        });
        cx.run_until_parked();
    };
    assert_eq!(front(cx), Some(SessionId::new(1, 1)), "the last one opened");

    show(cx, LOCAL, InWindow::Session { host: None, session: molf_proto::SessionId(2) });
    assert_eq!(front(cx), Some(SessionId::new(LOCAL, 2)));
    show(cx, LOCAL, InWindow::Session { host: Some("devbox".into()), session: molf_proto::SessionId(1) });
    assert_eq!(front(cx), Some(SessionId::new(1, 1)));
    show(cx, LOCAL, InWindow::Session { host: None, session: molf_proto::SessionId(2) });
    show(cx, 1, InWindow::Session { host: None, session: molf_proto::SessionId(1) });
    assert_eq!(front(cx), Some(SessionId::new(LOCAL, 2)), "devbox's daemon has no say in this window");
    show(cx, LOCAL, InWindow::Session { host: Some("devbox".into()), session: molf_proto::SessionId(1) });

    // Started on devbox by somebody else, and clicked before its list came.
    show(cx, LOCAL, InWindow::Session { host: Some("devbox".into()), session: molf_proto::SessionId(9) });
    assert_eq!(front(cx), Some(SessionId::new(1, 1)), "nothing to show yet");
    let info = {
        let mut info = devbox.0.sessions.borrow()[0].clone();
        info.id = molf_proto::SessionId(9);
        info.name = "started elsewhere".into();
        info
    };
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.on_update(1, Update::SessionAdded { session: info }, cx))
    });
    cx.run_until_parked();
    assert_eq!(front(cx), Some(SessionId::new(1, 9)), "shown once it is listed");

    show(cx, LOCAL, InWindow::Settings);
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings_window().is_some()));
}
