//! Agents that wait or have finished (S10, S11): notifications and "seen".

use super::*;

/// Tells the shell, as the daemon would, that session `id`'s agent is now in
/// `state` and nobody has looked since. The stand-in learns it too, so its
/// answer to `MarkSeen` carries the agent on.
fn agent_changed(cx: &mut TestAppContext, daemon: &Daemon, id: u64, state: molf_proto::AgentState) {
    agent_said(cx, daemon, id, state, None, None);
}

/// As [`agent_changed`], with what the agent needs and its own words.
fn agent_said(
    cx: &mut TestAppContext,
    daemon: &Daemon,
    id: u64,
    state: molf_proto::AgentState,
    need: Option<molf_proto::AgentNeed>,
    message: Option<&str>,
) {
    let info = {
        let mut sessions = daemon.0.sessions.borrow_mut();
        let info = sessions.iter_mut().find(|s| s.id.0 == id).expect("a made-up session");
        let message = message.map(str::to_string);
        info.agent = Some(molf_proto::AgentInfo {
            name: "claude-code".into(),
            state,
            need,
            message,
            progress: None,
            seen: false,
        });
        info.clone()
    };
    told(cx, info);
}

/// The shell hears `info` changed, and the second a note waits (D301)
/// passes.
fn told(cx: &mut TestAppContext, info: SessionInfo) {
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(crate::gui::table::LOCAL, Update::SessionChanged { session: info }, cx)
        })
    });
    cx.run_until_parked();
    cx.executor().advance_clock(molf_core::attention::DELAY);
    cx.run_until_parked();
}

/// Starts two terminals against `daemon`, with the window focused and system
/// notifications shown. The test platform shows nothing without an identity
/// (the real ones need none: Linux names the executable), and focuses no
/// window until something does, as the desktop does the real one.
fn start_focused(cx: &mut TestAppContext, daemon: &Daemon) -> AnyWindowHandle {
    let window = start_with(cx, 2, daemon.clone());
    cx.update(|cx| cx.set_app_identity("molf", "molf"));
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.connect_desktop(cx)));
    VisualTestContext::from_window(window, cx).update(|window, _| window.activate_window());
    cx.run_until_parked();
    window
}

/// S11: one system notification per transition into "waiting" and into
/// "finished" of a session out of sight, naming it; none for "working",
/// none for a report that repeats the state, none for the session in front of
/// the focused window.
#[gpui_kit::test]
fn an_agent_out_of_sight_notifies_once_per_transition(cx: &mut TestAppContext) {
    use molf_proto::AgentState;
    let daemon = Daemon::default();
    start_focused(cx, &daemon);
    let titles = |cx: &mut TestAppContext| -> Vec<String> {
        cx.shown_system_notifications().into_iter().map(|n| n.title.to_string()).collect()
    };

    agent_changed(cx, &daemon, 1, AgentState::Working);
    assert!(titles(cx).is_empty(), "working is nothing to tell: {:?}", titles(cx));
    agent_changed(cx, &daemon, 1, AgentState::Waiting);
    assert_eq!(titles(cx).len(), 1);
    assert!(titles(cx)[0].contains("session 1"), "names the session: {:?}", titles(cx));
    agent_changed(cx, &daemon, 1, AgentState::Waiting);
    assert_eq!(titles(cx).len(), 1, "a repeated report is not a new request");
    agent_changed(cx, &daemon, 1, AgentState::Done);
    assert_eq!(titles(cx).len(), 2);
    assert!(titles(cx)[1].contains("session 1"), "{:?}", titles(cx));
    // The name is the title as it is, and the body says what happened
    // and where, one line each.
    let bodies: Vec<String> = cx.shown_system_notifications().into_iter().map(|n| n.body.to_string()).collect();
    assert_eq!(bodies[0].lines().next(), Some("Waiting for you"), "{bodies:?}");
    assert_eq!(bodies[1].lines().next(), Some("Finished its turn"), "{bodies:?}");
    assert_eq!(bodies[1].lines().count(), 2, "and the folder: {bodies:?}");

    // Session 2 is the tab in front of the only, focused window.
    agent_changed(cx, &daemon, 2, AgentState::Waiting);
    assert_eq!(titles(cx).len(), 2, "the person is looking at it: {:?}", titles(cx));
}

/// D299: the note says what the agent needs, in the catalogue's words, and
/// then the agent's own; a turn that ended in an error says so.
#[gpui_kit::test]
fn a_note_says_what_the_agent_needs_and_in_its_own_words(cx: &mut TestAppContext) {
    use molf_proto::{AgentNeed, AgentState};
    let daemon = Daemon::default();
    start_focused(cx, &daemon);
    let bodies = |cx: &mut TestAppContext| -> Vec<String> {
        cx.shown_system_notifications().into_iter().map(|n| n.body.to_string()).collect()
    };
    agent_said(cx, &daemon, 1, AgentState::Waiting, Some(AgentNeed::Permission), Some("Allow Bash(cargo test)?"));
    assert_eq!(bodies(cx)[0], "Needs your permission\nAllow Bash(cargo test)?");
    agent_said(cx, &daemon, 1, AgentState::Failed, None, Some("API error:\n  overloaded"));
    assert_eq!(bodies(cx)[1], "Stopped with an error\nAPI error: overloaded", "on one line");
}

/// D301: by default a request and an error sound, a finished turn is
/// quiet.
#[gpui_kit::test]
fn a_finished_turn_is_quiet_and_a_request_sounds(cx: &mut TestAppContext) {
    use molf_proto::AgentState;
    let daemon = Daemon::default();
    start_focused(cx, &daemon);
    agent_changed(cx, &daemon, 1, AgentState::Waiting);
    agent_changed(cx, &daemon, 1, AgentState::Done);
    agent_changed(cx, &daemon, 1, AgentState::Working);
    agent_changed(cx, &daemon, 1, AgentState::Failed);
    let sounds: Vec<bool> = cx.shown_system_notifications().into_iter().map(|n| n.sound).collect();
    assert_eq!(sounds, [true, false, true]);
}

/// S10: a finished turn out of sight is seen when its tab comes to the front
/// of the focused window — said to the daemon once, not on every return.
#[gpui_kit::test]
fn returning_to_an_agents_tab_marks_it_seen_once(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_focused(cx, &daemon);
    let marked =
        |daemon: &Daemon| daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::MarkSeen { .. })).count();

    agent_changed(cx, &daemon, 1, molf_proto::AgentState::Done);
    assert_eq!(marked(&daemon), 0, "out of sight, nobody has looked");
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.simulate_keystrokes("alt-1");
    cx.run_until_parked();
    assert_eq!(marked(&daemon), 1);
    let seen = cx.update(|_, cx| shell::shell(cx).read(cx).session(SessionId::new(0, 1)).and_then(|s| s.agent.clone()));
    assert!(seen.is_some_and(|agent| agent.seen), "the daemon's answer is taken in");

    cx.simulate_keystrokes("alt-2");
    cx.simulate_keystrokes("alt-1");
    cx.run_until_parked();
    assert_eq!(marked(&daemon), 1, "seen once is seen");
}

/// The list after a reconnect is taken in whole: a turn finished in the
/// tab in front while the link was down is seen — said to the daemon once
/// the list is in, as on any return to the tab.
#[gpui_kit::test]
fn the_tab_in_front_is_seen_once_the_list_is_back(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_focused(cx, &daemon);
    let marked =
        |daemon: &Daemon| daemon.0.calls.borrow().iter().filter(|c| matches!(c, Call::MarkSeen { .. })).count();
    // Session 2 is the tab in front; its agent finished while nobody heard.
    if let Some(info) = daemon.0.sessions.borrow_mut().iter_mut().find(|s| s.id.0 == 2) {
        info.agent = Some(molf_proto::AgentInfo {
            name: "claude-code".into(),
            state: molf_proto::AgentState::Done,
            need: None,
            message: None,
            progress: None,
            seen: false,
        });
    }
    let events = daemon.0.events.borrow().clone().expect("connected");
    events.send(DriverEvent::Closed { intended: false });
    cx.run_until_parked();
    cx.executor().advance_clock(crate::gui::host::reach::RECONNECT_AFTER);
    cx.run_until_parked();
    assert_eq!(marked(&daemon), 1, "{:?}", daemon.0.calls.borrow());
}

/// D300: a program's notification out of sight is a note in its own words,
/// its title first when it gave one.
#[gpui_kit::test]
fn a_programs_notice_is_a_note_in_its_own_words(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    start_focused(cx, &daemon);
    let info = {
        let mut sessions = daemon.0.sessions.borrow_mut();
        let info = sessions.iter_mut().find(|s| s.id.0 == 1).expect("a made-up session");
        info.notice = Some(Box::new(molf_proto::ProgramNotice { title: "cargo".into(), body: "tests passed".into() }));
        info.clone()
    };
    told(cx, info);
    let bodies: Vec<String> = cx.shown_system_notifications().into_iter().map(|n| n.body.to_string()).collect();
    assert_eq!(bodies, ["cargo\ntests passed"]);
}

/// D301: a request the agent took back within its second — a permission
/// it granted itself, a question answered elsewhere — is no note.
#[gpui_kit::test]
fn a_request_gone_within_its_second_is_no_note(cx: &mut TestAppContext) {
    use molf_proto::AgentState;
    let daemon = Daemon::default();
    start_focused(cx, &daemon);
    let set = |cx: &mut TestAppContext, state| {
        let info = {
            let mut sessions = daemon.0.sessions.borrow_mut();
            let info = sessions.iter_mut().find(|s| s.id.0 == 1).expect("a made-up session");
            info.agent = Some(molf_proto::AgentInfo {
                name: "claude-code".into(),
                state,
                need: None,
                message: None,
                progress: None,
                seen: false,
            });
            info.clone()
        };
        cx.update(|cx| {
            shell::shell(cx).update(cx, |shell, cx| {
                shell.on_update(crate::gui::table::LOCAL, Update::SessionChanged { session: info }, cx)
            })
        });
        cx.run_until_parked();
    };
    set(cx, AgentState::Waiting);
    set(cx, AgentState::Working);
    cx.executor().advance_clock(molf_core::attention::DELAY);
    cx.run_until_parked();
    assert!(cx.shown_system_notifications().is_empty());
}
