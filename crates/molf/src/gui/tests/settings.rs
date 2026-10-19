//! The settings window (C13).

use super::*;

/// `ctrl-,` opens it once: a second press brings the same window back, and
/// its own button closes it.
#[gpui_kit::test]
fn the_settings_window_is_one_window(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-,");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    cx.simulate_keystrokes(window, "ctrl-,");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2, "a second settings window");
    let settings = settings_window(cx);
    let mut vcx = VisualTestContext::from_window(settings, cx);
    let title = vcx.debug_bounds("settings-page-title");
    assert!(title.is_some());
    cx.update(|cx| {
        let _ = settings.update(cx, |_, window, cx| crate::gui::settings::close_for_tests(window, cx));
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1);
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings_window()).is_none());
}

/// The gear in the top bar is the way in for someone who knows no key.
#[gpui_kit::test]
fn the_gear_opens_the_settings_window(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    press(cx, window, "open-settings");
    assert_eq!(cx.windows().len(), 2);
    let settings = settings_window(cx);
    assert!(has(cx, settings, "settings-page-title"));
}

/// A switch of the window's own is a key of `settings.json`, written
/// through the file — and the terminal hears of it.
#[gpui_kit::test]
fn a_switch_writes_settings_json(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-terminal");
    press(cx, settings, "copy-on-select");
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(text.contains("\"copy_on_select\": true"), "{text}");
    assert!(cx.update(|cx| shell::shell(cx).read(cx).settings().terminal.copy_on_select));
    // The segmented choice of the cursor, the same way.
    press(cx, settings, "cursor-shape-1");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"cursor\": \"bar\""), "{text}");
}

/// A setting of the daemon's is an edit sent to the daemon, which writes
/// the file; what the page shows is what the daemon says back.
#[gpui_kit::test]
fn a_daemon_setting_is_an_edit_for_the_daemon(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    let window = start_with(cx, 1, daemon.clone());
    let settings = open_settings(cx, window, "nav-background");
    assert!(daemon.0.calls.borrow().iter().any(|c| matches!(c, Call::SubscribeDaemonSettings)));
    press(cx, settings, "tray");
    let edit = daemon.0.calls.borrow().iter().find_map(|c| match c {
        Call::EditDaemonSettings { edits } => Some(edits.clone()),
        _ => None,
    });
    let edit = edit.expect("no edit sent");
    assert_eq!(edit[0].path, ["tray", "visible"]);
    assert_eq!(edit[0].value, Some(serde_json::json!(false)));
    assert!(cx.update(|cx| {
        !shell::shell(cx).read(cx).daemon_settings_of(crate::gui::table::LOCAL).unwrap().settings.tray.visible()
    }));
}

/// The pencil records the next keys; a key nobody has is saved at once,
/// the reset gives the shipped one back — both through `keymap.json`.
#[gpui_kit::test]
fn a_command_gets_new_keys_and_its_old_ones_back(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-keyboard");
    // The first row is "New terminal".
    press(cx, settings, "keys-change-0");
    cx.simulate_keystrokes(settings, "ctrl-alt-y");
    cx.run_until_parked();
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().keymap_file());
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(text.contains("\"ctrl-alt-y\": \"workspace::NewTerminal\""), "{text}");
    assert!(text.contains("\"ctrl-shift-t\": null"), "{text}");
    let keys = cx.update(|cx| {
        let loaded = shell::shell(cx).read(cx).keymap().loaded().clone();
        crate::gui::settings::keys_for_tests(&loaded, "workspace::NewTerminal")
    });
    assert_eq!(keys, ["ctrl-alt-y"]);

    press(cx, settings, "keys-reset-0");
    let keys = cx.update(|cx| {
        let loaded = shell::shell(cx).read(cx).keymap().loaded().clone();
        crate::gui::settings::keys_for_tests(&loaded, "workspace::NewTerminal")
    });
    assert_eq!(keys, ["ctrl-shift-t"]);
}

/// A key another command has is not taken without a question.
#[gpui_kit::test]
fn a_taken_key_asks_first(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-keyboard");
    press(cx, settings, "keys-change-0");
    cx.simulate_keystrokes(settings, "ctrl-shift-d");
    cx.run_until_parked();
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().keymap_file());
    assert!(!path.exists(), "saved without asking");
    assert!(has(cx, settings, "keys-recording"));
    press(cx, settings, "keys-save-anyway");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"ctrl-shift-d\": \"workspace::NewTerminal\""), "{text}");
}

/// D380: a row per note with its sound and a ▶ that plays it through the
/// shell's speaker at the chosen volume; the test note plays a finished
/// turn's.
#[cfg(not(windows))]
#[gpui_kit::test]
fn each_note_has_a_sound_row_with_a_play_button(cx: &mut TestAppContext) {
    use crate::gui::sound::Played;
    let window = start(cx, 1);
    let (_folder, glass, ping) = sound_folder(cx);
    let settings = open_settings(cx, window, "nav-notifications");
    for part in ["sound-done", "sound-waiting", "sound-done-play", "sound-waiting-play", "sound-volume"] {
        assert!(has(cx, settings, part), "no {part}");
    }
    assert!(!has(cx, settings, "sound-done-clear"), "a system sound has nothing to clear");

    press(cx, settings, "sound-done-play");
    press(cx, settings, "sound-waiting-play");
    assert_eq!(played(cx), [Played::File(glass.clone(), 0.6), Played::File(ping, 0.6)]);
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.test_notification(cx)));
    assert_eq!(played(cx).last(), Some(&Played::File(glass, 0.6)), "at once, though a sound just played");
}

#[cfg(target_os = "linux")]
#[gpui_kit::test]
fn choosing_a_file_is_first_even_with_a_long_sound_list(cx: &mut TestAppContext) {
    use molf_settings::gui::Sound;
    let window = start(cx, 1);
    let (folder, _, _) = sound_folder(cx);
    for index in 0..40 {
        std::fs::write(folder.path().join(format!("Sound-{index}.wav")), b"RIFF").unwrap();
    }
    let settings = open_settings(cx, window, "nav-notifications");
    press(cx, settings, "sound-done");
    VisualTestContext::from_window(settings, cx).simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes(settings, "down enter");
    cx.run_until_parked();
    assert!(cx.did_prompt_for_paths(), "the first item opens the file picker without scrolling");
    let picked = folder.path().join("custom.ogg");
    cx.simulate_path_prompt_response(|_| Some(vec![picked.clone()]));
    cx.run_until_parked();
    let sound = cx.update(|cx| shell::shell(cx).read(cx).settings().agent.sounds.done.clone());
    assert_eq!(sound, Sound::File(picked.display().to_string()));
}

/// D380: a file of the person's shows its name and a × that gives the
/// default back, taking the key out of `settings.json`.
#[cfg(not(windows))]
#[gpui_kit::test]
fn a_sound_file_clears_back_to_the_default(cx: &mut TestAppContext) {
    use molf_settings::gui::Sound;
    launch_with_settings(cx, Daemon::default(), Some(r#"{ "agent": { "sounds": { "done": "/sounds/peon.wav" } } }"#));
    let window = cx.windows()[0];
    let settings = open_settings(cx, window, "nav-notifications");
    assert!(has(cx, settings, "sound-done-clear"));
    assert!(!has(cx, settings, "sound-waiting-clear"));
    press(cx, settings, "sound-done-clear");
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("peon"), "{text}");
    let done = cx.update(|cx| shell::shell(cx).read(cx).settings().agent.sounds.done.clone());
    assert_eq!(done, Sound::Named("Glass".into()));
    assert!(!has(cx, settings, "sound-done-clear"));
}

/// D381: the one `agent.sound` of before leaves the file when a sound is
/// chosen, and the other note keeps the silence it was read as.
#[gpui_kit::test]
fn choosing_a_sound_takes_the_old_single_one_out(cx: &mut TestAppContext) {
    use molf_core::attention::Ask;
    use molf_settings::gui::Sound;
    launch_with_settings(cx, Daemon::default(), Some("{\n  // quiet\n  \"agent\": { \"sound\": \"none\" }\n}\n"));
    cx.update(|cx| {
        shell::shell(cx).update(cx, |shell, cx| shell.set_sound(Ask::Done, Some(Sound::Named("Hero".into())), cx))
    });
    cx.run_until_parked();
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("\"sound\""), "{text}");
    assert!(text.contains("// quiet"), "{text}");
    let sounds = cx.update(|cx| shell::shell(cx).read(cx).settings().agent.sounds.clone());
    assert_eq!((sounds.done, sounds.waiting), (Sound::Named("Hero".into()), Sound::None));
}

#[gpui_kit::test]
fn choosing_a_sound_keeps_the_other_notes_invalid_value(cx: &mut TestAppContext) {
    use molf_core::attention::Ask;
    use molf_settings::gui::Sound;
    launch_with_settings(
        cx,
        Daemon::default(),
        Some(r#"{ "agent": { "sound": "none", "sounds": { "waiting": "" /* fix later */ } } }"#),
    );
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_sound(Ask::Done, Some(Sound::System), cx)));
    cx.run_until_parked();
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.contains("\"sound\""), "{text}");
    assert!(text.contains(r#""waiting": """#) && text.contains("/* fix later */"), "{text}");
}

#[cfg(windows)]
#[gpui_kit::test]
fn windows_sound_rows_leave_playback_to_the_notification(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-notifications");
    for part in ["sound-done", "sound-waiting"] {
        assert!(has(cx, settings, part), "no {part}");
    }
    for part in ["sound-done-play", "sound-waiting-play", "sound-done-clear", "sound-waiting-clear", "sound-volume"] {
        assert!(!has(cx, settings, part), "unsupported {part}");
    }
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.test_notification(cx)));
    assert!(played(cx).is_empty());
}

/// D380: the volume is written when the slider is let go, and the next
/// sound plays at it.
#[cfg(not(windows))]
#[gpui_kit::test]
fn the_volume_slider_writes_when_let_go(cx: &mut TestAppContext) {
    use crate::gui::sound::Played;
    let window = start(cx, 1);
    let (_folder, glass, _) = sound_folder(cx);
    let settings = open_settings(cx, window, "nav-notifications");
    let mut vcx = VisualTestContext::from_window(settings, cx);
    vcx.run_until_parked();
    let bounds = vcx.debug_bounds("sound-volume").expect("no slider");
    let y = bounds.center().y;
    let from = point(bounds.left() + bounds.size.width * 0.6, y);
    let to = point(bounds.left() + bounds.size.width * 0.2, y);
    drag(&mut vcx, from, to);
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(text.contains("\"volume\""), "{text}");
    let volume = cx.update(|cx| shell::shell(cx).read(cx).settings().agent.volume.get());
    assert!((0.1..=0.3).contains(&volume), "{volume}");
    assert!(text.contains(&format!("\"volume\": {volume}")), "in hundredths: {text}");
    press(cx, settings, "sound-done-play");
    assert_eq!(played(cx), [Played::File(glass, volume)]);
}

#[cfg(not(windows))]
#[gpui_kit::test]
fn a_refused_volume_write_restores_the_slider(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-notifications");
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    // An editor leaves broken JSON between the read and the write. The
    // store retries the revision conflict, then refuses to replace it.
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{ unfinished").unwrap();
    let mut vcx = VisualTestContext::from_window(settings, cx);
    let bounds = vcx.debug_bounds("sound-volume").expect("no slider");
    let y = bounds.center().y;
    drag(
        &mut vcx,
        point(bounds.left() + bounds.size.width * 0.6, y),
        point(bounds.left() + bounds.size.width * 0.2, y),
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), "{ unfinished");
    let (volume, shown) = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        let (_, view) = shell.settings_window().unwrap();
        (shell.settings().agent.volume.get(), view.read(cx).volume_for_tests(cx))
    });
    assert_eq!(volume, 0.6);
    assert_eq!(shown, Some(volume));
}

/// D439: the added themes are in the registry the window picks from —
/// none of their files failed to load.
#[gpui_kit::test]
fn the_added_themes_load(cx: &mut TestAppContext) {
    let _window = start(cx, 1);
    let names: Vec<String> =
        cx.update(|cx| crate::gui::themes::available(cx).into_iter().map(|(name, _)| name.to_string()).collect());
    for name in [
        "Dracula",
        "Nord",
        "One Dark",
        "One Light",
        "Rosé Pine",
        "Rosé Pine Moon",
        "Rosé Pine Dawn",
        "Kanagawa Wave",
        "Kanagawa Dragon",
        "GitHub Dark",
        "GitHub Light",
        "Night Owl",
        "Material Palenight",
        "SynthWave '84",
        "Monokai Pro",
        "Nightfox",
        "Tokyo Day",
    ] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
}

fn settings_view(cx: &mut TestAppContext) -> gpui_kit::Entity<crate::gui::settings::SettingsView> {
    cx.update(|cx| shell::shell(cx).read(cx).settings_window().expect("the settings window").1)
}

type Rect = gpui_kit::Bounds<gpui_kit::Pixels>;

/// Every row the page drew: its number, its text and its control.
fn drawn_rows(cx: &mut TestAppContext, settings: AnyWindowHandle) -> Vec<(usize, Rect, Rect)> {
    cx.run_until_parked();
    let rows = cx.update(|_| crate::gui::settings::rows_for_tests());
    let mut vcx = VisualTestContext::from_window(settings, cx);
    (0..rows)
        .filter_map(|row| {
            let text = vcx.debug_bounds(leak(format!("settings-row-{row}-text")))?;
            let control = vcx.debug_bounds(leak(format!("settings-row-{row}-control")))?;
            Some((row, text, control))
        })
        .collect()
}

/// D442: however narrow the window, a row keeps its control inside the page
/// and its text readable — the control goes under the text where it would
/// leave the text too little room beside it — and the keyboard's columns go
/// under each command's name. Before, the text of a row was squeezed to a
/// few letters and ran far down the page.
#[gpui_kit::test]
fn rows_keep_their_controls_inside_a_narrow_page(cx: &mut TestAppContext) {
    use crate::gui::settings::{Agent, Section};
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-appearance");
    let view = settings_view(cx);
    // Microphone lists the real devices on a thread of its own, which layer
    // 2 cannot have (voice.rs); its rows are the same widgets.
    let sections = [
        Section::Appearance,
        Section::Terminal,
        Section::Notifications,
        Section::Keyboard,
        Section::Host,
        Section::Sessions,
        Section::Agents,
        Section::Agent(Agent::Claude),
        Section::Accounts,
        Section::Integrations,
        Section::Dictation,
        Section::Devices,
        Section::Background,
    ];
    let mut checked = 0;
    for width in [520., 380.] {
        cx.simulate_window_resize(settings, gpui_kit::size(px(width), px(700.)));
        cx.run_until_parked();
        assert!(!has(cx, settings, "nav-appearance"), "the list of sections beside a page in {width}");
        for section in sections {
            cx.update(|cx| view.update(cx, |view, cx| view.go(section, cx)));
            cx.run_until_parked();
            let page = VisualTestContext::from_window(settings, cx).debug_bounds("settings-page").expect("the page");
            assert!(page.right() <= px(width), "{section:?}: the page {page:?} in {width}");
            for (row, text, control) in drawn_rows(cx, settings) {
                assert!(
                    control.left() >= page.left() && control.right() <= page.right(),
                    "{section:?} in {width}: row {row}'s control {control:?} leaves the page {page:?}"
                );
                assert!(text.size.width >= px(120.), "{section:?} in {width}: row {row}'s text {text:?}");
                checked += 1;
            }
        }
        // The theme rows of Appearance: the control under the text.
        cx.update(|cx| view.update(cx, |view, cx| view.go(Section::Appearance, cx)));
        let rows = drawn_rows(cx, settings);
        let (_, text, control) = rows[1];
        assert!(control.top() >= text.bottom(), "the dark theme's control under its text in {width}");
        assert!(control.left() <= text.left() + px(1.), "from the text's left edge in {width}");
        cx.update(|cx| view.update(cx, |view, cx| view.go(Section::Keyboard, cx)));
        cx.run_until_parked();
        let name = VisualTestContext::from_window(settings, cx)
            .debug_bounds("keys-name-workspace::NewTerminal")
            .expect("the keyboard's first command");
        assert!(name.size.width >= px(120.), "a command's name {name:?} in {width}");
    }
    assert!(checked > 40, "{checked} rows looked at");
}

/// D442: in a wide window the layout is as it was — the list of sections
/// beside the page, every control of Appearance beside its text.
#[gpui_kit::test]
fn a_wide_window_keeps_controls_beside_the_text(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-appearance");
    cx.simulate_window_resize(settings, gpui_kit::size(px(1100.), px(760.)));
    assert!(has(cx, settings, "nav-appearance"));
    assert!(!has(cx, settings, "settings-sections-button"));
    let rows = drawn_rows(cx, settings);
    assert_eq!(rows.len(), 5, "Mode, the two themes, Zoom, Language");
    for (row, text, control) in rows {
        assert!(control.left() >= text.right(), "row {row}: control {control:?} beside text {text:?}");
        assert!(control.top() < text.bottom() && control.bottom() > text.top(), "row {row}: on one line");
        assert!(text.size.width >= px(200.), "row {row}: text {text:?}");
    }
}

/// D442: in a narrow window the list of sections steps aside for the page
/// and comes back in its place from "All settings"; a pick from it shows
/// the page again, and a wide window has the list beside the page again.
#[gpui_kit::test]
fn a_narrow_window_shows_the_sections_from_a_button(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-appearance");
    assert!(!has(cx, settings, "settings-sections-button"));
    cx.simulate_window_resize(settings, gpui_kit::size(px(520.), px(700.)));
    cx.run_until_parked();
    assert!(!has(cx, settings, "nav-terminal"));
    assert!(has(cx, settings, "settings-page"));
    press(cx, settings, "settings-sections-button");
    assert!(has(cx, settings, "nav-terminal"));
    assert!(!has(cx, settings, "settings-page"), "the list in the page's place");
    press(cx, settings, "nav-terminal");
    assert!(!has(cx, settings, "nav-terminal"));
    assert!(has(cx, settings, "font-size-value"), "the Terminal page");
    cx.simulate_window_resize(settings, gpui_kit::size(px(1100.), px(760.)));
    cx.run_until_parked();
    assert!(has(cx, settings, "nav-terminal"));
    assert!(!has(cx, settings, "settings-sections-button"));
}
