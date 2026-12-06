//! The session switcher: every session by name, folder and terminal
//! title, the most recently looked at first. `Enter` shows the session where
//! it is; `switcher::ShowHere` opens it in this window. Choosing never
//! changes a session's folder, process or place in the list.

use super::table::Key;
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _,
    command::{Command, CommandItem, CommandState},
    h_flex, v_flex,
};
use gpui_kit::{App, AppContext as _, Context, Entity, Focusable as _, SharedString, Window, div, prelude::*};
use molf_keymap::actions::switcher::ShowHere;
use molf_layout::Place;

use super::{
    palette::{Needle, fuzzy_score, haystack},
    shell,
};
use crate::gui::scale::{rems_from_px, scaled_px};
use crate::t;

struct Switcher {
    window: molf_layout::WindowId,
    search: Entity<CommandState>,
    visible: Vec<Key>,
}

pub fn open(window_id: molf_layout::WindowId, window: &mut Window, cx: &mut App) {
    let search = cx.new(|cx| CommandState::new(window, cx));
    let view = cx.new(|cx| {
        cx.observe(&shell::shell(cx), |_, _, cx| cx.notify()).detach();
        Switcher { window: window_id, search: search.clone(), visible: Vec::new() }
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let view = view.clone();
        dialog
            .w(scaled_px(660., window))
            .p_0()
            .close_button(false)
            .content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| {
        let handle = search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
}

impl Switcher {
    fn confirm(&mut self, index: usize, here: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.visible.get(index).copied() else { return };
        window.close_dialog(cx);
        let this_window = self.window;
        shell::later(cx, move |shell, cx| {
            if shell.session(session).is_none() {
                return;
            }
            if here {
                shell.show_at(session, Place::Window(this_window), cx);
            } else {
                let window = shell.window_of_session(session).unwrap_or(this_window);
                shell.reveal(session, window, cx);
            }
        });
    }
}

impl Render for Switcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let needle = Needle::new(&self.search.read(cx).query(cx));
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        self.visible.clear();
        let items: Vec<CommandItem> = shell
            .sessions_by_recency()
            .into_iter()
            .filter_map(|(key, session)| {
                let cwd = session.cwd.display();
                fuzzy_score(&needle, &haystack(&format!("{} {} {}", session.name, cwd, session.title)))?;
                self.visible.push(key);
                let label = SharedString::from(session.name.clone());
                // The folder and the title are two facts, not one phrase:
                // the message puts them together.
                let detail = SharedString::from(if session.title.is_empty() {
                    cwd
                } else {
                    t!("switcher-detail", folder = cwd, title = session.title.as_str())
                });
                let location = match shell.window_of_session(key) {
                    Some(window) if window != self.window => {
                        shell.model().window(window).map(|w| t!("session-in-window", n = w.number)).unwrap_or_default()
                    }
                    None => t!("switcher-hidden"),
                    _ => String::new(),
                };
                let location = SharedString::from(location);
                Some(CommandItem::new().label(label.clone()).child(move |_, cx| {
                    v_flex()
                        .w_full()
                        .gap(rems_from_px(3.))
                        .child(
                            h_flex()
                                .w_full()
                                .gap(rems_from_px(12.))
                                .child(div().flex_1().child(label.clone()))
                                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(location.clone())),
                        )
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(detail.clone()))
                }))
            })
            .collect();
        let owner = cx.weak_entity();
        div()
            .key_context("SessionSwitcher")
            // Into this window rather than where it is; a command of its
            // own, so the key is the person's to choose.
            .on_action(cx.listener(|this, _: &ShowHere, window, cx| {
                if let Some(index) = this.search.read(cx).selected_index() {
                    this.confirm(index.row, true, window, cx);
                }
            }))
            .child(
                Command::new(&self.search)
                    .bordered(false)
                    .filterable(false)
                    .placeholder(t!("switcher-placeholder"))
                    .max_h(rems_from_px(420.))
                    .items(items)
                    .empty(|_, _, _| div().p_4().child(t!("switcher-empty")))
                    .footer(|_, window, cx| {
                        // The key as it is bound now, since it is the
                        // person's to change.
                        let key = window.bindings_for_action(&ShowHere).last().map(|binding| {
                            binding
                                .keystrokes()
                                .iter()
                                .map(|key| key.display(cx.platform_info().os).to_string())
                                .collect::<Vec<_>>()
                                .join(" ")
                        });
                        let help = match key {
                            Some(key) => t!("switcher-help", key = key),
                            None => t!("switcher-help-unbound"),
                        };
                        div().w_full().p_2().text_xs().text_color(cx.theme().muted_foreground).child(help)
                    })
                    .on_query(|_, window, _| window.refresh())
                    .on_confirm(move |index, window, cx| {
                        let _ = owner.update(cx, |this, cx| this.confirm(index.row, false, window, cx));
                    }),
            )
    }
}
