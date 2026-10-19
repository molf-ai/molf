//! C12 / D438: real picker input, global colors, terminal entities and the
//! settings file, including dismissal paths that skip dialog callbacks.

use gpui_kit::{
    Focusable as _,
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
fn hover_previews_and_click_confirms_from_the_settings_button(cx: &mut TestAppContext) {
    let window = start(cx, 1);
    let settings = open_settings(cx, window, "nav-appearance");
    press(cx, settings, "browse-theme-dark");
    assert!(has(cx, settings, "theme-picker"));
    let mut vcx = VisualTestContext::from_window(settings, cx);
    vcx.simulate_input("Ayu");
    let at = center(&mut vcx, "theme-picker-row-Ayu Light");
    vcx.simulate_mouse_move(at, None, Modifiers::default());
    vcx.run_until_parked();
    assert_eq!(theme(cx).theme_name().as_ref(), "Ayu Light");
    let path = cx.update(|cx| shell::shell(cx).read(cx).dirs().settings_file());
    assert!(!path.exists());
    press(cx, settings, "theme-picker-row-Ayu Light");
    assert!(!dialog_open(cx, settings));
    assert_eq!(theme(cx).theme_name().as_ref(), "Ayu Light");
    assert!(std::fs::read_to_string(path).unwrap().contains("Ayu Light"));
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
    press(cx, settings, "browse-theme-light");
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
