//! The window's commands (W11): each one a model call through
//! [`shell::later`], on the window it was given in.

use gpui_kit::{Context, Window, prelude::*};
use molf_keymap::actions::{
    appearance, daemon as daemon_actions, integrations as integration_actions, keymap as keymap_actions,
    projects as projects_actions, sessions as sessions_actions, settings as settings_actions, workspace as ws_actions,
};
use molf_layout::{Place, Side};
use molf_settings::gui::Mode;

use super::WindowView;
use crate::gui::{
    shell::{self, config::FileToOpen},
    table::LOCAL,
};
use crate::t;

fn side(dir: molf_keymap::Direction) -> Side {
    match dir {
        molf_keymap::Direction::Up => Side::Up,
        molf_keymap::Direction::Down => Side::Down,
        molf_keymap::Direction::Left => Side::Left,
        molf_keymap::Direction::Right => Side::Right,
    }
}

/// The root a window's commands are registered on.
type Root = gpui_kit::Stateful<gpui_kit::Div>;

impl WindowView {
    pub(super) fn new_terminal(
        &mut self,
        place: impl FnOnce(&molf_layout::Window) -> Place + 'static,
        cx: &mut Context<Self>,
    ) {
        self.act(cx, move |shell, id, cx| {
            let Some(window) = shell.model().window(id) else { return };
            let place = place(window);
            // On the host of the tab in front, where the person is.
            let (host, cwd) = shell.new_terminal_at(id, None);
            shell.spawn_at(host, cwd, place, cx);
        });
    }

    /// "New session on…": the connected hosts to choose from, this
    /// one first; the session opens in this window's active group, in that
    /// host's home.
    pub(super) fn new_session_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let choices: Vec<crate::gui::picker::Choice> = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            shell
                .spawn_targets()
                .into_iter()
                .map(|c| crate::gui::picker::Choice {
                    label: shell.host_name(c),
                    detail: (c == LOCAL).then(|| t!("host-this-machine")),
                    value: c.to_string(),
                })
                .collect()
        };
        crate::gui::picker::open(
            choices,
            t!("host-pick-placeholder"),
            t!("host-pick-none"),
            move |value, cx| {
                let Ok(host) = value.parse() else { return };
                shell::later(cx, move |shell, cx| {
                    let home = shell.home_or_root(host);
                    shell.spawn_at(host, home, Place::Window(id), cx);
                });
            },
            window,
            cx,
        );
    }

    fn switch_project(&self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let choices = shell::shell(cx).read(cx).project_choices(id);
        if choices.is_empty() {
            return;
        }
        crate::gui::picker::open(
            choices,
            t!("project-switch-placeholder"),
            t!("project-switch-none"),
            move |value, cx| {
                let Ok(space) = serde_json::from_str(&value) else { return };
                shell::later(cx, move |shell, cx| shell.enter_space(id, space, cx));
            },
            window,
            cx,
        );
    }

    /// Every command of the window, on its root.
    pub(super) fn register_actions(&self, root: Root, cx: &mut Context<Self>) -> Root {
        let root = self.layout_actions(root, cx);
        let root = self.tab_actions(root, cx);
        self.app_actions(root, cx)
    }

    /// New terminals, sessions, hosts, windows; closing, pinning and moving a tab.
    fn layout_actions(&self, root: Root, cx: &mut Context<Self>) -> Root {
        root.on_action(
            cx.listener(|this, _: &ws_actions::NewTerminal, _, cx| this.new_terminal(|w| Place::Window(w.id), cx)),
        )
        .on_action(cx.listener(|this, _: &ws_actions::NewSessionOn, window, cx| this.new_session_on(window, cx)))
        // An agent where the work is, a worktree for a new task (D315, D318).
        .on_action(
            cx.listener(|this, _: &ws_actions::NewAgent, _, cx| this.act(cx, |shell, id, cx| shell.new_agent(id, cx))),
        )
        // The other agent of the "+" menu (D445).
        .on_action(
            cx.listener(|this, _: &ws_actions::NewCodex, _, cx| this.act(cx, |shell, id, cx| shell.new_codex(id, cx))),
        )
        .on_action(cx.listener(|this, _: &ws_actions::NewWorktree, window, cx| {
            crate::gui::worktrees::sheet::open(this.id, window, cx)
        }))
        .on_action(
            cx.listener(|_, _: &ws_actions::ConnectHost, window, cx| crate::gui::host::add::open_add(None, window, cx)),
        )
        .on_action(
            cx.listener(|_, _: &ws_actions::DisconnectHost, window, cx| {
                crate::gui::host::disconnect_picker(window, cx)
            }),
        )
        // Projects in the list (S12).
        .on_action(cx.listener(|this, _: &projects_actions::Add, window, cx| {
            crate::gui::sessions::add_project::open_add(this.id, window, cx)
        }))
        .on_action(cx.listener(|_, _: &projects_actions::AddFolder, window, cx| {
            crate::gui::sessions::add_project::open_add_folder(window, cx)
        }))
        .on_action(cx.listener(|_, _: &projects_actions::Remove, window, cx| {
            crate::gui::sessions::add_project::open_remove(window, cx)
        }))
        .on_action(cx.listener(|this, _: &ws_actions::SplitRight, _, cx| {
            this.new_terminal(|w| Place::Edge { group: w.active_group(), side: Side::Right }, cx)
        }))
        .on_action(cx.listener(|this, _: &ws_actions::SplitDown, _, cx| {
            this.new_terminal(|w| Place::Edge { group: w.active_group(), side: Side::Down }, cx)
        }))
        .on_action(cx.listener(|this, _: &ws_actions::NewWindow, _, cx| {
            this.new_terminal(|_| Place::NewWindow { bounds: None }, cx)
        }))
        .on_action(cx.listener(|this, _: &ws_actions::CloseTab, _, cx| {
            this.act(cx, |shell, id, cx| {
                if let Some(tab) = shell.model().selected_tab(id) {
                    shell.close_tab(tab, cx);
                }
            })
        }))
        .on_action(cx.listener(|this, _: &molf_keymap::actions::sessions::TogglePin, _, cx| {
            this.act(cx, |shell, id, cx| {
                let model = shell.model();
                if let Some(session) = model.selected_tab(id).and_then(|t| model.tab(t)).and_then(|t| t.session()) {
                    shell.toggle_pin(session, cx);
                }
            })
        }))
        // Out into a window of its own, or — from a window whose only
        // terminal it is — back to where it came from (W11, W22).
        .on_action(cx.listener(|this, _: &ws_actions::DetachTab, window, cx| {
            // A window of its own beside this one; X11 honours the spot.
            let b = window.bounds();
            let bounds = molf_layout::Bounds {
                x: f32::from(b.origin.x) + 40.0,
                y: f32::from(b.origin.y) + 40.0,
                width: f32::from(b.size.width),
                height: f32::from(b.size.height),
            };
            this.with_model(cx, move |ws, id| drop(ws.detach(id, Some(bounds))))
        }))
        .on_action(cx.listener(|this, action: &ws_actions::MoveTabToWindow, _, cx| {
            let number = action.window as u32;
            this.with_model(cx, move |ws, id| {
                let target = ws.window_numbered(number).map(|w| w.id);
                if let (Some(target), Some(tab)) = (target, ws.selected_tab(id))
                    && target != id
                {
                    let _ = ws.move_tab(tab, Place::Window(target));
                }
            })
        }))
    }

    /// Moving between tabs and panes, the list, the palette and the switcher.
    fn tab_actions(&self, root: Root, cx: &mut Context<Self>) -> Root {
        root.on_action(
            cx.listener(|this, _: &ws_actions::NextTab, _, cx| this.with_model(cx, |ws, id| drop(ws.cycle(id, 1)))),
        )
        .on_action(
            cx.listener(|this, _: &ws_actions::PreviousTab, _, cx| {
                this.with_model(cx, |ws, id| drop(ws.cycle(id, -1)))
            }),
        )
        .on_action(cx.listener(|this, _: &ws_actions::MoveTabLeft, _, cx| {
            this.act(cx, |shell, id, cx| shell.shift_tab(id, -1, cx))
        }))
        .on_action(cx.listener(|this, _: &ws_actions::MoveTabRight, _, cx| {
            this.act(cx, |shell, id, cx| shell.shift_tab(id, 1, cx))
        }))
        .on_action(cx.listener(|this, action: &ws_actions::ActivateTab, _, cx| {
            let n = action.0 as usize;
            this.with_model(cx, move |ws, id| drop(ws.activate_nth(id, n)))
        }))
        .on_action(cx.listener(|this, action: &sessions_actions::ShowNth, _, cx| {
            let n = action.0 as usize;
            this.act(cx, move |shell, id, cx| {
                // Counted as the list shows them, in their groups (S12).
                let Some(session) = n.checked_sub(1).and_then(|i| shell.listed().get(i).copied()) else {
                    return;
                };
                shell.reveal(session, id, cx);
                // The keyboard goes where the session landed, which is another
                // window when it was open there.
                let there = shell.window_of_session(session).unwrap_or(id);
                shell.focus_terminal(there, cx);
            })
        }))
        .on_action(cx.listener(|this, action: &ws_actions::FocusPane, _, cx| {
            let dir = side(action.dir);
            this.with_model(cx, move |ws, id| drop(ws.focus(id, dir)))
        }))
        .on_action(cx.listener(|this, action: &ws_actions::MoveTabToPane, _, cx| {
            let dir = side(action.dir);
            this.with_model(cx, move |ws, id| drop(ws.move_to_pane(id, dir)))
        }))
        .on_action(cx.listener(|this, _: &ws_actions::ToggleSidebar, _, cx| {
            this.act(cx, |shell, id, cx| {
                let edge = shell.list_edge();
                shell.apply(cx, |ws| ws.toggle_list(id, edge)).ok();
            })
        }))
        // The Changes panel (D300): dropping it closes it.
        .on_action(cx.listener(|this, _: &ws_actions::ToggleChanges, window, cx| {
            let id = this.id;
            this.changes = match this.changes.take() {
                Some(_) => None,
                None => Some(cx.new(|cx| crate::gui::changes::ChangesPanel::new(id, window, cx))),
            };
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ws_actions::FocusSidebar, _, cx| {
            // Into the list, showing it if it is hidden (W10, S2): its group
            // becomes the active one, and the keyboard follows the model there.
            this.act(cx, |shell, id, cx| {
                let edge = shell.list_edge();
                shell
                    .apply(cx, |ws| {
                        let tab = ws.show_list(id, edge)?;
                        ws.select(tab)
                    })
                    .ok();
            })
        }))
        .on_action(cx.listener(|this, _: &ws_actions::CommandPalette, window, cx| {
            crate::gui::palette::open(this.id, this.root_focus.clone(), window, cx)
        }))
        .on_action(cx.listener(|this, _: &ws_actions::SwitchProject, window, cx| this.switch_project(window, cx)))
        .on_action(cx.listener(|this, _: &ws_actions::NextProject, _, cx| {
            this.act(cx, |shell, id, cx| shell.switch_project(id, 1, cx))
        }))
        .on_action(cx.listener(|this, _: &ws_actions::PreviousProject, _, cx| {
            this.act(cx, |shell, id, cx| shell.switch_project(id, -1, cx))
        }))
        .on_action(cx.listener(|this, _: &ws_actions::SwitchSession, window, cx| {
            crate::gui::switcher::open(this.id, window, cx)
        }))
    }

    /// Appearance, settings and files, phones, quitting, and a drag's Escape.
    fn app_actions(&self, root: Root, cx: &mut Context<Self>) -> Root {
        root.on_action(
            cx.listener(|_, _: &appearance::BrowseThemes, window, cx| crate::gui::theme_picker::open(window, cx)),
        )
        .on_action(cx.listener(|this, action: &appearance::SelectTheme, _, cx| {
            let name = action.name.clone();
            this.act(cx, move |shell, _, cx| shell.select_theme(&name, cx))
        }))
        .on_action(cx.listener(|this, _: &appearance::SelectModeSystem, _, cx| {
            this.act(cx, |shell, _, cx| shell.select_mode(Mode::System, cx))
        }))
        .on_action(cx.listener(|this, _: &appearance::SelectModeLight, _, cx| {
            this.act(cx, |shell, _, cx| shell.select_mode(Mode::Light, cx))
        }))
        .on_action(cx.listener(|this, _: &appearance::SelectModeDark, _, cx| {
            this.act(cx, |shell, _, cx| shell.select_mode(Mode::Dark, cx))
        }))
        // On the host of the tab in front (spec/remote.md RM12).
        .on_action(cx.listener(|this, _: &settings_actions::Open, _, cx| {
            let host = shell::shell(cx).read(cx).host_for(this.id);
            crate::gui::settings::open_on(None, Some(host), cx)
        }))
        .on_action(cx.listener(|this, _: &settings_actions::OpenFile, _, cx| {
            this.act(cx, |shell, id, cx| shell.open_config_file(FileToOpen::Settings, id, cx))
        }))
        .on_action(cx.listener(|this, _: &keymap_actions::OpenFile, _, cx| {
            this.act(cx, |shell, id, cx| shell.open_config_file(FileToOpen::Keymap, id, cx))
        }))
        .on_action(cx.listener(|this, _: &daemon_actions::OpenFile, _, cx| {
            // The daemon of the tab in front: its machine's file.
            this.act(cx, |shell, id, cx| shell.open_config_file(FileToOpen::Daemon(shell.host_for(id)), id, cx))
        }))
        // The phones live on the settings window's Devices page (C13):
        // the list there, and the pairing dialog over it.
        .on_action(cx.listener(|_, _: &daemon_actions::PairPhone, _, cx| crate::gui::pairing::pair_phone(cx)))
        .on_action(cx.listener(|_, _: &daemon_actions::PairedDevices, _, cx| {
            crate::gui::settings::open(Some(crate::gui::settings::Section::Devices), cx)
        }))
        // The clipboard through the host of the tab in front (D405).
        .on_action(cx.listener(|this, _: &integration_actions::PublishClipboard, _, cx| {
            let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else { return };
            this.act(cx, move |shell, id, cx| {
                let host = shell.host_for(id);
                if text.trim().is_empty() {
                    shell.notice(crate::t!("publish-clipboard-empty"), cx);
                } else if shell.paste_ready(host) {
                    shell.publish(host, molf_proto::PasteSource::Text { content: text }, None, None);
                }
            })
        }))
        .on_action(cx.listener(|this, _: &ws_actions::Quit, _, cx| this.act(cx, |shell, _, cx| shell.quit(cx))))
        .on_action(cx.listener(|this, _: &ws_actions::QuitAndStopSessions, _, cx| {
            this.act(cx, |shell, _, cx| shell.quit_and_stop(cx))
        }))
        .on_action(cx.listener(Self::cancel_drag))
    }
}
