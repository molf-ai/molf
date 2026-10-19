//! C12 / D438: real picker input, global colors, terminal entities and the
//! settings file, including dismissal paths that skip dialog callbacks.

use gpui_kit::{
    Focusable as _, ScrollDelta, ScrollWheelEvent, TouchPhase,
    component::{Theme, ThemeMode, WindowExt as _},
};

use super::*;

const SETTINGS: &str = r#"{
    // Keep this comment when confirming a preview.
    "appearance": { "light": "Flexoki Light", "dark": "Tokyo Night", "mode": "system", "zoom": 1.25 }
}"#;

fn launch_picker(cx: &mut TestAppContext) -> (AnyWindowHandle, PathBuf, Theme) {
    launch_with_settings(cx, Daemon::default(), Some(SETTINGS));
    let window = cx.windows()[0];
    let (path, original) =
        cx.update(|cx| (shell::shell(cx).read(cx).dirs().settings_file(), Theme::global(cx).clone()));
    open_picker(cx, window);
    (window, path, original)
}

fn open_picker(cx: &mut TestAppContext, window: AnyWindowHandle) {
    // The headless platform starts with inactive windows; blur events only
    // describe the focus path of an active window.
    VisualTestContext::from_window(window, cx).update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "ctrl-k ctrl-t");
    cx.run_until_parked();
    assert!(has(cx, window, "theme-picker"));
}

fn theme(cx: &mut TestAppContext) -> Theme {
    cx.update(|cx| Theme::global(cx).clone())
}

fn assert_restored(cx: &mut TestAppContext, original: &Theme) {
    let now = theme(cx);
    assert!(Rc::ptr_eq(&now.light_theme, &original.light_theme));
    assert!(Rc::ptr_eq(&now.dark_theme, &original.dark_theme));
    assert_eq!(serde_json::to_value(now).unwrap(), serde_json::to_value(original).unwrap());
}

#[gpui_kit::test]
fn down_previews_every_terminal_without_writing_or_changing_geometry(cx: &mut TestAppContext) {
    let daemon = Daemon::default();
    launch_with_settings(cx, daemon.clone(), Some(SETTINGS));
    let window = cx.windows()[0];
    cx.simulate_keystrokes(window, "ctrl-shift-t");
    cx.run_until_parked();
    cx.simulate_keystrokes(window, "ctrl-shift-n");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    let (path, views) = cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        (
            shell.dirs().settings_file(),
            shell.sessions().iter().map(|(id, _)| shell.view(*id).unwrap().clone()).collect::<Vec<_>>(),
        )
    });
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    let original = theme(cx);
    let looks = cx.update(|cx| views.iter().map(|view| view.read(cx).look_for_tests().clone()).collect::<Vec<_>>());
    open_picker(cx, window);
    assert!(has(cx, window, "theme-picker-current"));
    let bounds = VisualTestContext::from_window(window, cx).debug_bounds("theme-picker").unwrap();
    daemon.0.calls.borrow_mut().clear();
    cx.simulate_keystrokes(window, "down");
    cx.run_until_parked();
    let preview = theme(cx);
    assert_ne!(preview.theme_name(), original.theme_name());
    assert_ne!(preview.colors, original.colors);
    assert_eq!(preview.font_family, original.font_family);
    assert_eq!(preview.mono_font_family, original.mono_font_family);
    assert_eq!(preview.font_size, original.font_size);
    assert_eq!(preview.mono_font_size, original.mono_font_size);
    assert_eq!(preview.radius, original.radius);
    assert_eq!(preview.radius_lg, original.radius_lg);
    assert_eq!(bounds, VisualTestContext::from_window(window, cx).debug_bounds("theme-picker").unwrap());
    cx.update(|cx| {
        let shell = shell::shell(cx).read(cx);
        for (view, before) in views.iter().zip(&looks) {
            let now = view.read(cx).look_for_tests();
            assert_eq!(now.colors, shell.look(cx).colors);
            assert_ne!(now.colors, before.colors);
            assert_eq!(now.font_family, before.font_family);
            assert_eq!(now.font_size, before.font_size);
        }
        assert!(shell.config.writing.is_none());
        assert!(shell.config.queued.is_empty());
    });
    assert_eq!(std::fs::read_to_string(&path).unwrap(), SETTINGS);
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before);
    assert!(daemon.0.calls.borrow().iter().any(|call| matches!(call, Call::SetTheme(_))));
    assert!(!daemon.0.calls.borrow().iter().any(|call| matches!(call, Call::Attach { .. } | Call::Resize { .. })));
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert_restored(cx, &original);
    cx.update(|cx| {
        for (view, before) in views.iter().zip(&looks) {
            assert_eq!(view.read(cx).look_for_tests(), before);
        }
    });
}

#[gpui_kit::test]
fn escape_restores_both_slots_and_mode_even_with_a_query(cx: &mut TestAppContext) {
    let (window, path, original) = launch_picker(cx);
    for query in ["Ayu Dark", "Ayu Light"] {
        cx.simulate_keystrokes(window, "ctrl-a");
        cx.simulate_input(window, query);
        cx.run_until_parked();
        assert_eq!(theme(cx).theme_name().as_ref(), query);
    }
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
    assert_restored(cx, &original);
    assert_eq!(std::fs::read_to_string(path).unwrap(), SETTINGS);
    assert!(terminal_focused(window, 1, cx));
}

#[gpui_kit::test]
fn enter_saves_the_preview_with_the_existing_settings_writer(cx: &mut TestAppContext) {
    let (window, path, original) = launch_picker(cx);
    cx.simulate_keystrokes(window, "down");
    let picked = theme(cx);
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
    assert_eq!(theme(cx).theme_name(), picked.theme_name());
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains("// Keep this comment"));
    let settings = cx.update(|cx| shell::shell(cx).read(cx).settings().appearance.clone());
    match picked.mode {
        ThemeMode::Dark => {
            assert_eq!(settings.dark, picked.theme_name().as_ref());
            assert_eq!(settings.light, original.light_theme.name.as_ref());
            assert_eq!(settings.mode, molf_settings::gui::Mode::Dark);
        }
        ThemeMode::Light => {
            assert_eq!(settings.light, picked.theme_name().as_ref());
            assert_eq!(settings.dark, original.dark_theme.name.as_ref());
            assert_eq!(settings.mode, molf_settings::gui::Mode::Light);
        }
    }
}

#[gpui_kit::test]
fn typing_filters_fuzzily_and_an_empty_list_cannot_confirm(cx: &mut TestAppContext) {
    let (window, path, original) = launch_picker(cx);
    cx.simulate_input(window, "ayu lt");
    cx.run_until_parked();
    assert!(has(cx, window, "theme-picker-row-Ayu Light"));
    assert!(!has(cx, window, "theme-picker-row-Ayu Dark"));
    assert_eq!(theme(cx).theme_name().as_ref(), "Ayu Light");
    cx.simulate_input(window, "zzzz");
    cx.run_until_parked();
    assert!(!has(cx, window, "theme-picker-row-Ayu Light"));
    cx.simulate_keystrokes(window, "enter");
    assert!(dialog_open(cx, window));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), SETTINGS);
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert_restored(cx, &original);
}

#[gpui_kit::test]
fn hover_previews_and_click_confirms_from_the_settings_row(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-appearance");
    press(cx, settings, "theme-dark");
    assert!(has(cx, settings, "theme-picker"));
    let mut vcx = VisualTestContext::from_window(settings, cx);
    vcx.simulate_input("Kanagawa");
    vcx.run_until_parked();
    assert_eq!(theme(cx).theme_name().as_ref(), "Kanagawa Dragon", "the first match is shown");
    let mut vcx = VisualTestContext::from_window(settings, cx);
    let at = center(&mut vcx, "theme-picker-row-Kanagawa Wave");
    vcx.simulate_mouse_move(at, None, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(theme(cx).theme_name().as_ref(), "Kanagawa Wave");
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    assert!(!path.exists());
    press(cx, settings, "theme-picker-row-Kanagawa Wave");
    assert!(!dialog_open(cx, settings));
    assert_eq!(theme(cx).theme_name().as_ref(), "Kanagawa Wave");
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains("\"dark\": \"Kanagawa Wave\""), "{text}");
    assert!(!text.contains("\"mode\""), "the row's slot alone: {text}");
}

#[gpui_kit::test]
fn closing_or_losing_focus_restores_the_preview(cx: &mut TestAppContext) {
    let (window, path, original) = launch_picker(cx);
    for close in [true, false] {
        cx.simulate_keystrokes(window, "down");
        assert_ne!(theme(cx).theme_name(), original.theme_name());
        VisualTestContext::from_window(window, cx).update(|window, cx| {
            if close {
                window.close_dialog(cx);
            } else {
                let view = shell::shell(cx).read(cx).view(SessionId::new(0, 1)).unwrap().clone();
                window.focus(&view.focus_handle(cx), cx);
                assert!(view.focus_handle(cx).is_focused(window));
            }
        });
        cx.run_until_parked();
        assert!(
            !dialog_open(cx, window),
            "direct close: {close}; terminal focused: {}",
            terminal_focused(window, 1, cx)
        );
        assert_restored(cx, &original);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SETTINGS);
        if close {
            open_picker(cx, window);
        }
    }
}

#[gpui_kit::test]
fn the_palette_offers_select_theme(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    cx.simulate_keystrokes(window, "ctrl-shift-p");
    cx.simulate_input(window, "appearance::BrowseThemes");
    cx.run_until_parked();
    assert!(has(cx, window, "palette-row-appearance::BrowseThemes"));
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    assert!(has(cx, window, "theme-picker"));
}

#[gpui_kit::test]
fn leaving_the_window_or_closing_it_restores_the_theme(cx: &mut TestAppContext) {
    let (window, path, original) = launch_picker(cx);
    cx.simulate_keystrokes(window, "down");
    cx.update(|cx| crate::gui::settings::open_on(None, None, cx));
    cx.run_until_parked();
    let settings = settings_window(cx);
    VisualTestContext::from_window(settings, cx).update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
    assert_restored(cx, &original);

    press(cx, settings, "nav-appearance");
    press(cx, settings, "theme-light");
    cx.simulate_keystrokes(settings, "down");
    assert_ne!(theme(cx).theme_name(), original.theme_name());
    VisualTestContext::from_window(settings, cx).update(|window, cx| crate::gui::settings::close_for_tests(window, cx));
    cx.run_until_parked();
    assert_restored(cx, &original);
    assert_eq!(std::fs::read_to_string(path).unwrap(), SETTINGS);
}

#[gpui_kit::test]
fn reopening_keeps_a_single_preview_and_the_original_snapshot(cx: &mut TestAppContext) {
    let (window, _, original) = launch_picker(cx);
    cx.simulate_keystrokes(window, "down");
    let preview = theme(cx);
    VisualTestContext::from_window(window, cx).update(crate::gui::theme_picker::open);
    cx.run_until_parked();
    assert_eq!(theme(cx).theme_name(), preview.theme_name());
    cx.simulate_keystrokes(window, "escape");
    cx.run_until_parked();
    assert!(!dialog_open(cx, window));
    assert_restored(cx, &original);
}

/// The window's material and the settings page's island as the settings
/// window last drew them.
fn drawn(cx: &mut TestAppContext) -> (gpui_kit::Hsla, gpui_kit::Hsla) {
    cx.update(|cx| {
        let (_, view) = shell::shell(cx).read(cx).settings_window().expect("the settings window");
        view.read(cx).drawn_for_tests().expect("drawn")
    })
}

fn terminal_look(cx: &mut TestAppContext) -> crate::gui::look::TerminalLook {
    cx.update(|cx| shell::shell(cx).read(cx).view(SessionId::new(0, 1)).unwrap().read(cx).look_for_tests().clone())
}

/// D442: the arrows of the picker a Settings row opens repaint what is
/// drawn — the settings window's own material and island, the terminal —
/// and nothing that runs while it is open puts the settings' theme back:
/// later frames, a write of another key, the file read again. Before, any
/// write of `settings.json` applied the whole appearance under the preview.
#[gpui_kit::test]
fn the_preview_is_drawn_and_nothing_puts_the_settings_theme_back(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(SETTINGS));
    let window = cx.windows()[0];
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let settings = open_settings(cx, window, "nav-appearance");
    VisualTestContext::from_window(settings, cx).update(|window, _| window.activate_window());
    cx.run_until_parked();
    let original = theme(cx);
    let (before, look_before) = (drawn(cx), terminal_look(cx));
    press(cx, settings, "theme-light");
    cx.simulate_keystrokes(settings, "down");
    cx.run_until_parked();
    let previewed = theme(cx);
    assert_ne!(previewed.theme_name(), original.theme_name());
    let shown = drawn(cx);
    assert_ne!(shown, before, "the settings window is drawn in the preview");
    let expected = cx.update(|cx| {
        let surfaces = crate::gui::look::Surfaces::new(&shell::shell(cx).read(cx).settings().window);
        let chrome = crate::gui::look::Chrome::of(Theme::global(cx));
        (surfaces.frame(&chrome), surfaces.island(&chrome))
    });
    assert_eq!(shown, expected);
    let look = terminal_look(cx);
    assert_ne!(look.colors, look_before.colors, "the terminal is drawn in the preview");

    let still = |cx: &mut TestAppContext, after: &str| {
        assert_eq!(theme(cx).theme_name(), previewed.theme_name(), "after {after}");
        assert_eq!(theme(cx).colors, previewed.colors, "after {after}");
        assert_eq!(drawn(cx), shown, "after {after}");
        assert_eq!(terminal_look(cx).colors, look.colors, "after {after}");
        assert!(has(cx, settings, "theme-picker"), "after {after}");
    };
    cx.run_until_parked();
    still(cx, "later frames");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.set_volume(0.3, cx)));
    cx.run_until_parked();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"volume\": 0.3"), "{text}");
    still(cx, "a write of another key");
    cx.update(|cx| shell::shell(cx).update(cx, |shell, cx| shell.apply_config(true, cx)));
    cx.run_until_parked();
    still(cx, "the file read again");

    cx.simulate_keystrokes(settings, "escape");
    cx.run_until_parked();
    assert!(!dialog_open(cx, settings));
    assert_eq!(theme(cx).theme_name(), original.theme_name());
    assert_eq!(drawn(cx), before);
    assert_eq!(terminal_look(cx), look_before);
}

/// D442: a row of Settings opens the picker on its own slot — that mode's
/// themes only, the slot's theme shown at once though the other mode is on
/// screen — and Enter writes that slot alone: the mode stays the person's,
/// and the theme of the mode on screen comes back.
#[gpui_kit::test]
fn a_settings_row_picks_its_own_slot_and_leaves_the_mode(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(SETTINGS));
    let window = cx.windows()[0];
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    let settings = open_settings(cx, window, "nav-appearance");
    VisualTestContext::from_window(settings, cx).update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(theme(cx).theme_name().as_ref(), "Flexoki Light");
    press(cx, settings, "theme-dark");
    assert!(has(cx, settings, "theme-picker-current"));
    assert!(has(cx, settings, "theme-picker-row-Ayu Dark"));
    assert!(!has(cx, settings, "theme-picker-row-Ayu Light"), "a light theme in the dark slot's list");
    assert_eq!(theme(cx).theme_name().as_ref(), "Tokyo Night", "the highlighted slot is shown at once");
    cx.simulate_keystrokes(settings, "down");
    cx.run_until_parked();
    let picked = theme(cx);
    assert!(picked.is_dark());
    assert_ne!(picked.theme_name().as_ref(), "Tokyo Night");
    cx.simulate_keystrokes(settings, "enter");
    cx.run_until_parked();
    assert!(!dialog_open(cx, settings));
    assert!(std::fs::read_to_string(&path).unwrap().contains("// Keep this comment"));
    let appearance = cx.update(|cx| shell::shell(cx).read(cx).settings().appearance.clone());
    assert_eq!(appearance.dark, picked.theme_name().as_ref());
    assert_eq!(appearance.light, "Flexoki Light");
    assert_eq!(appearance.mode, molf_settings::gui::Mode::System);
    assert_eq!(theme(cx).theme_name().as_ref(), "Flexoki Light", "the desktop's mode shows its own theme");

    // Escape from the dark slot's list gives the light theme back.
    press(cx, settings, "theme-dark");
    assert!(theme(cx).is_dark());
    cx.simulate_keystrokes(settings, "escape");
    cx.run_until_parked();
    assert_eq!(theme(cx).theme_name().as_ref(), "Flexoki Light");
    assert_eq!(cx.update(|cx| shell::shell(cx).read(cx).settings().appearance.clone()), appearance);
}

/// D442: the list a Settings row opens scrolls under the pointer the click
/// left on it. A scroll ends the resting pointer as a move does, and the row
/// it brings under the pointer is shown. Before, each such row came back to
/// the resting guard, which put the highlight on the slot's theme again and
/// scrolled the list back to the top.
#[gpui_kit::test]
fn the_slot_list_scrolls_under_the_pointer_the_click_left(cx: &mut TestAppContext) {
    launch_with_settings(cx, Daemon::default(), Some(SETTINGS));
    let window = cx.windows()[0];
    let settings = open_settings(cx, window, "nav-appearance");
    VisualTestContext::from_window(settings, cx).update(|window, _| window.activate_window());
    cx.run_until_parked();
    press(cx, settings, "theme-dark");
    assert_eq!(theme(cx).theme_name().as_ref(), "Tokyo Night");
    let mut vcx = VisualTestContext::from_window(settings, cx);
    let at = vcx.update(|window, _| window.mouse_position());
    let first = vcx.debug_bounds("theme-picker-row-Tokyo Night").expect("the slot's theme first");
    let picker = vcx.debug_bounds("theme-picker").expect("the picker");
    assert!(picker.contains(&at), "the click left the pointer {at:?} over the list {picker:?}");

    let scroll = |touch_phase, y: f32| ScrollWheelEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.), px(y))),
        modifiers: Modifiers::default(),
        touch_phase,
    };
    for (phase, y) in
        [(TouchPhase::Started, 0.), (TouchPhase::Moved, -120.), (TouchPhase::Moved, -120.), (TouchPhase::Ended, 0.)]
    {
        vcx.simulate_event(scroll(phase, y));
    }
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(settings, cx);
    if let Some(now) = vcx.debug_bounds("theme-picker-row-Tokyo Night") {
        assert!(now.top() <= first.top() - px(200.), "the list scrolled: its first row from {first:?} to {now:?}");
    }
    let shown = theme(cx);
    assert!(shown.is_dark(), "a theme of the slot");
    assert_ne!(shown.theme_name().as_ref(), "Tokyo Night", "the row the scroll brought under the pointer");
    let row = vcx
        .debug_bounds(leak(format!("theme-picker-row-{}", shown.theme_name())))
        .expect("the shown theme's row in sight");
    assert!((row.center().y - at.y).abs() < row.size.height, "{row:?} under the pointer {at:?}");

    cx.simulate_keystrokes(settings, "escape");
    cx.run_until_parked();
    assert!(!dialog_open(cx, settings));
    assert_eq!(theme(cx).theme_name().as_ref(), "Flexoki Light");
}
