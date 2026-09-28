//! What the application does with no window to ask: the menu bar and the
//! Dock on macOS, where molf stays running after its last window closes.
//! A focused window handles these first; these are what answers when none
//! is open.

use gpui::{App, Menu, MenuItem, OsAction, SystemMenuType};
use molf_keymap::actions::{app, appearance, daemon, sessions, terminal, voice, window as window_actions, workspace};

use super::shell::later;
use crate::t;

/// The Dock icon clicked, or molf opened again, with no window on screen.
pub fn reopen(cx: &mut App) {
    later(cx, |shell, cx| shell.show_windows(cx));
}

pub fn init(cx: &mut App) {
    cx.on_action(|_: &workspace::Quit, cx| later(cx, |shell, cx| shell.quit(cx)));
    cx.on_action(|_: &workspace::QuitAndStopSessions, cx| later(cx, |shell, cx| shell.quit_and_stop(cx)));
    cx.on_action(|_: &workspace::NewWindow, cx| later(cx, |shell, cx| shell.show_windows(cx)));
    cx.on_action(|_: &workspace::NewTerminal, cx| later(cx, |shell, cx| shell.show_windows(cx)));
    cx.on_action(|_: &app::Settings, cx| later(cx, |shell, cx| shell.open_settings(cx)));
    cx.on_action(|_: &daemon::PairPhone, cx| later(cx, |shell, cx| shell.pair_phone(cx)));
    cx.on_app_quit(|cx| {
        let shell = super::shell::shell(cx);
        shell.update(cx, |shell, cx| shell.save_before_quit(cx));
        async {}
    })
    .detach();
    cx.on_action(|_: &app::Hide, cx| cx.hide());
    cx.on_action(|_: &app::HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &app::ShowAll, cx| cx.unhide_other_apps());
    #[cfg(target_os = "macos")]
    {
        cx.on_action(|_: &app::About, _| super::mac::about());
        cx.on_action(|_: &window_actions::BringAllToFront, _| super::mac::bring_all_to_front());
    }
}

/// The menu bar (C15), on macOS only: Linux keeps its windows free of one
/// (C12). Every item is a command of the registry under its own name, so a
/// binding changed in `keymap.json` shows beside it; set again whenever the
/// keymap is.
pub fn set_menus(cx: &mut App) {
    if !cfg!(target_os = "macos") {
        return;
    }
    cx.set_menus([
        Menu::new(t!("menu-app")).items([
            item(app::About),
            MenuItem::separator(),
            item(app::Settings),
            MenuItem::separator(),
            MenuItem::os_submenu(t!("menu-services"), SystemMenuType::Services),
            MenuItem::separator(),
            item(app::Hide),
            item(app::HideOthers),
            item(app::ShowAll),
            MenuItem::separator(),
            item(workspace::Quit),
        ]),
        Menu::new(t!("menu-file")).items([
            item(workspace::NewTerminal),
            item(workspace::NewWindow),
            MenuItem::separator(),
            item(workspace::SplitRight),
            item(workspace::SplitDown),
            MenuItem::separator(),
            item(workspace::DetachTab),
            MenuItem::separator(),
            item(workspace::CloseTab),
            item(workspace::CloseWindow),
        ]),
        Menu::new(t!("menu-edit")).items([
            os(terminal::Copy, OsAction::Copy),
            os(terminal::Paste, OsAction::Paste),
            MenuItem::separator(),
            item(terminal::Find),
            item(terminal::FindNext),
            item(terminal::FindPrevious),
        ]),
        Menu::new(t!("menu-view")).items([
            item(workspace::ToggleSidebar),
            item(workspace::CommandPalette),
            item(workspace::SwitchSession),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new(t!("menu-appearance")).items([
                MenuItem::action(t!("menu-appearance-system"), appearance::SelectModeSystem),
                MenuItem::action(t!("menu-appearance-light"), appearance::SelectModeLight),
                MenuItem::action(t!("menu-appearance-dark"), appearance::SelectModeDark),
            ])),
            MenuItem::separator(),
            item(window_actions::ToggleFullScreen),
        ]),
        Menu::new(t!("menu-session")).items([
            item(sessions::TogglePin),
            item(voice::Dictate),
            MenuItem::separator(),
            item(daemon::PairPhone),
            item(daemon::PairedDevices),
            MenuItem::separator(),
            item(workspace::QuitAndStopSessions),
        ]),
        Menu::new(t!("menu-window")).items([
            item(window_actions::Minimize),
            item(window_actions::Zoom),
            MenuItem::separator(),
            item(workspace::PreviousTab),
            item(workspace::NextTab),
            item(workspace::MoveTabLeft),
            item(workspace::MoveTabRight),
            MenuItem::separator(),
            item(workspace::ClearNotifications),
            MenuItem::separator(),
            item(window_actions::BringAllToFront),
        ]),
        Menu::new(t!("menu-help")),
    ]);
    #[cfg(target_os = "macos")]
    super::mac::adopt_help_menu();
}

fn label(action: &dyn gpui::Action) -> String {
    molf_keymap::command(action.name())
        .and_then(|spec| spec.label.key_for(None))
        .map(crate::i18n::label)
        .unwrap_or_default()
}

fn item(action: impl gpui::Action) -> MenuItem {
    MenuItem::action(label(&action), action)
}

fn os(action: impl gpui::Action, os_action: OsAction) -> MenuItem {
    MenuItem::os_action(label(&action), action, os_action)
}
