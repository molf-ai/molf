//! Dictation (V1–V8, D203, D214).

use super::*;

/// V1–V2: the key opens the microphone for the terminal it is pressed in,
/// and there is one recording for the whole window process: cancelled from
/// another terminal, it is gone. Stopping is not tested here — it sends the
/// recording to the service from a thread of its own, which the test
/// scheduler cannot follow (TS2); the live layer does that end to end.
#[gpui_kit::test]
fn dictation_is_for_the_terminal_it_started_in_and_cancelled_from_anywhere(cx: &mut TestAppContext) {
    launch(cx, Daemon::default());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            // No microphone here: a recording nobody feeds stays open.
            shell.voice.open_with(|_, ended| Ok(molf_voice::Recorder::fed(molf_voice::SAMPLE_RATE, ended).0));
            let window = shell.model().windows()[0].id;
            shell.spawn_at(crate::gui::table::LOCAL, PathBuf::from("/"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    let window = cx.windows()[0];
    let dictation = |cx: &mut TestAppContext| {
        cx.update(|cx| shell::shell(cx).read(cx).dictation().map(|d| (d.phase, d.target.session)))
    };

    cx.simulate_keystrokes(window, "alt-1");
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    assert_eq!(dictation(cx), Some((crate::gui::voice::Phase::Recording, SessionId::new(0, 1))));

    cx.simulate_keystrokes(window, "alt-2");
    cx.run_until_parked();
    assert_eq!(dictation(cx).map(|d| d.1), Some(SessionId::new(0, 1)), "the target does not follow the focus");
    window
        .update(cx, |_, window, cx| window.dispatch_action(Box::new(molf_keymap::actions::voice::Cancel), cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(dictation(cx), None);
}

/// V8: with voice off in the daemon the key does nothing at all; the
/// daemon turning it on, the same key records.
#[gpui_kit::test]
fn dictation_does_not_start_while_the_daemon_has_voice_off(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    daemon.0.voice_off.set(true);
    launch(cx, daemon);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            // No microphone here: a recording nobody feeds stays open.
            shell.voice.open_with(|_, ended| Ok(molf_voice::Recorder::fed(molf_voice::SAMPLE_RATE, ended).0));
            let window = shell.model().windows()[0].id;
            shell.spawn_at(crate::gui::table::LOCAL, PathBuf::from("/"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    let window = cx.windows()[0];
    let recording = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).dictation().is_some());

    cx.simulate_keystrokes(window, "alt-1");
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    assert!(!recording(cx), "no recording while voice is off");

    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(
                crate::gui::table::LOCAL,
                Update::StateChanged(molf_proto::StateChange { voice: Some(true), ..Default::default() }),
                cx,
            )
        })
    });
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    assert!(recording(cx), "the same key records once the daemon says voice is on");
    // Ended here, not by the teardown: a recorder thread outliving the
    // test wakes the scheduler from the wrong thread.
    window
        .update(cx, |_, window, cx| window.dispatch_action(Box::new(molf_keymap::actions::voice::Cancel), cx))
        .unwrap();
    cx.run_until_parked();
    assert!(!recording(cx));
}

/// V5: the pill sits in the terminal the text will go to, and a window that
/// does not show that terminal says so in its top bar instead. Escape
/// discards while the microphone is open, and so does the pill's cross.
#[gpui_kit::test]
fn the_pill_is_in_the_target_and_escape_or_the_cross_discards(cx: &mut TestAppContext) {
    launch(cx, Daemon::default());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            // No microphone here: a recording nobody feeds stays open.
            shell.voice.open_with(|_, ended| Ok(molf_voice::Recorder::fed(molf_voice::SAMPLE_RATE, ended).0));
            let window = shell.model().windows()[0].id;
            shell.spawn_at(crate::gui::table::LOCAL, PathBuf::from("/"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    let window = cx.windows()[0];
    let recording = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).dictation().is_some());
    let mut vcx = VisualTestContext::from_window(window, cx);
    let shown = |vcx: &mut VisualTestContext, selector: &'static str| {
        vcx.run_until_parked();
        vcx.debug_bounds(selector).is_some()
    };

    vcx.simulate_keystrokes("alt-1 ctrl-q");
    assert!(shown(&mut vcx, "Stop and paste here"), "the pill is in the target");
    assert!(!shown(&mut vcx, "Stop recording and put the text into the terminal"), "and nowhere else");

    vcx.simulate_keystrokes("alt-2");
    assert!(!shown(&mut vcx, "Stop and paste here"));
    assert!(shown(&mut vcx, "Stop recording and put the text into the terminal"), "the top bar says it instead");

    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!recording(cx), "escape discards from any terminal");

    let mut vcx = VisualTestContext::from_window(window, cx);
    vcx.simulate_keystrokes("alt-1 ctrl-q");
    let cross = center(&mut vcx, "Discard the recording");
    vcx.simulate_click(cross, Modifiers::default());
    vcx.run_until_parked();
    assert!(!recording(cx), "the cross discards");
}

/// D203: whose daemon recognises — the one `voice.host` names; without a
/// name, the session's own host when its daemon has voice on, else the
/// first that has.
#[gpui_kit::test]
fn dictation_goes_to_the_host_that_can_hear_it(cx: &mut TestAppContext) {
    let here = Daemon::default();
    here.0.voice_off.set(true);
    launch_with_settings(cx, here, Some(r#"{ "hosts": ["devbox"] }"#));
    let hearer = |cx: &mut TestAppContext, near| cx.update(|cx| shell::shell(cx).read(cx).voice_host(near));
    assert_eq!(hearer(cx, Some(0)), Some(1), "this machine has voice off: devbox hears it");
    assert_eq!(hearer(cx, None), Some(1));

    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(
                0,
                Update::StateChanged(molf_proto::StateChange { voice: Some(true), ..Default::default() }),
                cx,
            )
        })
    });
    assert_eq!(hearer(cx, Some(0)), Some(0), "the session's own host first");
    assert_eq!(hearer(cx, Some(1)), Some(1));

    // Named in the settings: that one, whatever session is dictated into.
    let edit = molf_settings::Edit::set(&["voice", "host"], "devbox");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.edit_settings(vec![edit], cx)));
    cx.run_until_parked();
    assert_eq!(hearer(cx, Some(0)), Some(1));
}

/// D214: which host recognises is the app's setting, on Microphone,
/// and says in words what that means now; a daemon's Dictation page only
/// points there.
#[gpui_kit::test]
fn runs_on_is_on_the_apps_microphone_page(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "hosts": ["devbox"], "voice": { "host": "devbox" } }"#));
    // Microphone itself lists the real devices on a thread of its own,
    // which layer 2 cannot have: its row is seen in layer 3.
    cx.update(|cx| crate::gui::settings::open_on(Some(crate::gui::settings::Section::Dictation), None, cx));
    cx.run_until_parked();
    let settings = *cx.windows().last().unwrap();
    let mut vcx = VisualTestContext::from_window(settings, cx);
    assert!(vcx.debug_bounds("runs-on").is_none(), "not among the daemon's");
    assert!(vcx.debug_bounds("go-runs-on").is_some(), "a pointer to it");
    // Named there, and devbox hears: the dictation goes to it.
    let hearer = cx.update(|cx| shell::shell(cx).read(cx).voice_host(Some(0)));
    assert_eq!(hearer, Some(1));
}

/// D255: Runs on is there only while there is something to choose — voice
/// on in two hosts or more — and the daemon's Dictation page points to
/// it only then; with one, neither is drawn.
#[gpui_kit::test]
fn runs_on_only_with_two_hosts_that_hear(cx: &mut TestAppContext) {
    use molf_core::provider::Choice;
    let here = Daemon::default();
    here.0.voice_off.set(true);
    launch_with_settings(cx, here, Some(r#"{ "hosts": ["devbox"] }"#));
    let choice = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).voice_choice());
    assert_eq!(choice(cx), None, "devbox alone hears: nothing to choose");
    cx.update(|cx| crate::gui::settings::open_on(Some(crate::gui::settings::Section::Dictation), None, cx));
    cx.run_until_parked();
    let settings = *cx.windows().last().unwrap();
    let mut vcx = VisualTestContext::from_window(settings, cx);
    assert!(vcx.debug_bounds("go-runs-on").is_none(), "no pointer to a row that is not there");

    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(
                0,
                Update::StateChanged(molf_proto::StateChange { voice: Some(true), ..Default::default() }),
                cx,
            )
        })
    });
    assert_eq!(choice(cx), Some(Choice::Automatic));
    let mut vcx = VisualTestContext::from_window(settings, cx);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("go-runs-on").is_some(), "two hear: the pointer is back");
}

/// D214: with "Runs on" naming a host that cannot hear, the reason
/// said is that host's — out of reach, or dictation off there — and
/// not "set voice.enabled in daemon.json", which would send the person
/// to the wrong file.
#[gpui_kit::test]
fn the_reason_dictation_cannot_start_names_the_chosen_host(cx: &mut TestAppContext) {
    use crate::gui::voice::NoHearer;
    launch_with_settings(
        cx,
        Daemon::default(),
        Some(r#"{ "hosts": ["devbox", "mute-box"], "voice": { "host": "mute-box" } }"#),
    );
    let why = |cx: &mut TestAppContext| cx.update(|cx| shell::shell(cx).read(cx).voice_unavailable());
    assert_eq!(why(cx), Some(NoHearer::Away("mute-box".into())), "this machine hears, but it is not chosen");
    assert!(why(cx).unwrap().sentence(String::new).contains("can't reach"));

    let edit = molf_settings::Edit::set(&["voice", "host"], "devbox");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.edit_settings(vec![edit], cx)));
    cx.run_until_parked();
    assert_eq!(why(cx), None);
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(
                1,
                Update::StateChanged(molf_proto::StateChange { voice: Some(false), ..Default::default() }),
                cx,
            )
        })
    });
    let name = cx.update(|cx| shell::shell(cx).read(cx).host_name(1));
    assert_eq!(why(cx), Some(NoHearer::OffThere(name)));

    cx.update(|cx| {
        shell::shell(cx)
            .update(cx, |shell, cx| shell.edit_settings(vec![molf_settings::Edit::remove(&["voice", "host"])], cx))
    });
    cx.run_until_parked();
    assert_eq!(why(cx), None, "automatic: this machine hears");
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            shell.on_update(
                0,
                Update::StateChanged(molf_proto::StateChange { voice: Some(false), ..Default::default() }),
                cx,
            )
        })
    });
    assert_eq!(why(cx), Some(NoHearer::Nowhere));
}

/// D387: the press that opens the microphone also asks the host that will
/// hear to get ready, so a model that has to load does so while the person
/// speaks.
#[gpui_kit::test]
fn the_hearer_is_asked_to_get_ready_when_the_recording_starts(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    launch(cx, daemon.clone());
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| {
            // No microphone here: a recording nobody feeds stays open.
            shell.voice.open_with(|_, ended| Ok(molf_voice::Recorder::fed(molf_voice::SAMPLE_RATE, ended).0));
            let window = shell.model().windows()[0].id;
            shell.spawn_at(crate::gui::table::LOCAL, PathBuf::from("/"), Place::Window(window), cx);
        })
    });
    cx.run_until_parked();
    let asked =
        |daemon: &Daemon| daemon.0.calls.borrow().iter().filter(|call| matches!(call, Call::PrepareTranscribe)).count();
    assert_eq!(asked(&daemon), 0);
    let window = cx.windows()[0];
    cx.simulate_keystrokes(window, "alt-1");
    cx.simulate_keystrokes(window, "ctrl-q");
    cx.run_until_parked();
    assert_eq!(asked(&daemon), 1, "asked once, at the start");
    // Ended here, not by the teardown (see above).
    window
        .update(cx, |_, window, cx| window.dispatch_action(Box::new(molf_keymap::actions::voice::Cancel), cx))
        .unwrap();
    cx.run_until_parked();
}

/// D385, D387: with whisper as the host's provider the Dictation page has
/// whisper's own options instead of Google's key — where it computes goes
/// into that host's daemon.json — and "Load now" says where the model runs.
#[gpui_kit::test]
fn whisper_has_its_own_options_and_says_where_it_runs(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let mut json = molf_settings::document::defaults::<molf_settings::DaemonSettings>(molf_platform::Platform::Linux);
    json["voice"]["enabled"] = serde_json::json!(true);
    json["voice"]["provider"] = serde_json::json!("whisper");
    *daemon.0.daemon_json.borrow_mut() = Some(json);
    launch(cx, daemon.clone());
    cx.update(|cx| crate::gui::settings::open_on(Some(crate::gui::settings::Section::Dictation), None, cx));
    cx.run_until_parked();
    let settings = *cx.windows().last().unwrap();
    assert!(has(cx, settings, "whisper-device-0"), "where it computes");
    assert!(!has(cx, settings, "show-key"), "no Google key for a model on the host");
    assert!(has(cx, settings, "whisper-unchecked"));

    press(cx, settings, "whisper-device-2");
    let json = daemon.0.daemon_json.borrow().clone().unwrap();
    assert_eq!(json["voice"]["whisper"]["device"], serde_json::json!("cpu"));

    press(cx, settings, "whisper-check");
    assert!(has(cx, settings, "whisper-ready"), "the host said where it runs");
    assert!(daemon.0.calls.borrow().iter().any(|call| matches!(call, Call::PrepareTranscribe)));
}
