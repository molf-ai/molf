//! The command palette (C11): every command the registry offers, by its name
//! and its key, with fuzzy search over the name and the identifier. A command
//! that cannot run here is shown dimmed, with why. A choice dispatches the
//! same action a key would, into the focus the palette was opened from.

use gpui::{App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Global, SharedString, Window, div, prelude::*, px};
use gpui_component::{
    ActiveTheme as _, Disableable as _, WindowExt as _,
    command::{Command, CommandItem, CommandState},
    h_flex, v_flex,
};
use molf_keymap::COMMANDS;
use serde_json::Value;

use super::shell::{self, Shell};
use crate::{i18n, t, themes};

#[derive(Clone)]
struct Row {
    id: &'static str,
    args: Option<Value>,
    label: String,
}

impl Row {
    fn identity(&self) -> String {
        format!("{}:{:?}", self.id, self.args)
    }
}

/// Commands by when they were last run from here, newest first.
#[derive(Default)]
struct RecentCommands(Vec<String>);

impl Global for RecentCommands {}

/// A subsequence matcher, shared with the session switcher. Case is folded on
/// copies; the labels shown are never changed. Space-separated words may
/// match different parts of the text in any order.
pub(super) fn fuzzy_score(query: &str, text: &str) -> Option<usize> {
    let hay: Vec<char> = text.to_lowercase().chars().collect();
    let mut total = 0;
    for word in query.to_lowercase().split_whitespace() {
        let mut offset = 0;
        let mut last = None;
        for needle in word.chars() {
            let at = offset + hay[offset..].iter().position(|c| *c == needle)?;
            total += match last {
                Some(previous) => at - previous - 1,
                None => at,
            };
            last = Some(at);
            offset = at + 1;
        }
    }
    Some(total)
}

struct Palette {
    window: molf_layout::WindowId,
    /// Where the keyboard was when the palette opened: commands run there.
    origin: FocusHandle,
    search: Entity<CommandState>,
    rows: Vec<Row>,
    visible: Vec<usize>,
}

pub fn open(window_id: molf_layout::WindowId, fallback: FocusHandle, window: &mut Window, cx: &mut App) {
    let origin = window.focused(cx).unwrap_or(fallback);
    let search = cx.new(|cx| CommandState::new(window, cx));
    let mut rows: Vec<Row> = COMMANDS
        .iter()
        .filter(|spec| spec.palette)
        .flat_map(|spec| {
            spec.invocations().into_iter().map(|invocation| Row { id: spec.id, args: invocation.args, label: i18n::label(invocation.label) })
        })
        .collect();
    // Commands whose argument only the moment knows: the themes there are,
    // the other windows there are (W11, C12).
    for (name, _) in themes::available(cx) {
        rows.push(Row {
            id: "appearance::SelectTheme",
            args: Some(serde_json::json!({ "name": name.as_ref() })),
            label: t!("cmd-appearance-select-theme", name = name.as_ref()),
        });
    }
    let others: Vec<u32> =
        shell::shell(cx).read(cx).model.windows().iter().filter(|w| w.id != window_id).map(|w| w.number).collect();
    for number in others {
        rows.push(Row {
            id: "workspace::MoveTabToWindow",
            args: Some(serde_json::json!({ "window": number })),
            label: t!("cmd-workspace-move-tab-to-window", window = number),
        });
    }
    let recent = &cx.default_global::<RecentCommands>().0;
    rows.sort_by_key(|row| (recent.iter().position(|id| *id == row.identity()).unwrap_or(usize::MAX), row.label.clone()));
    let view = cx.new(|cx| {
        cx.observe(&shell::shell(cx), |_, _, cx| cx.notify()).detach();
        Palette { window: window_id, origin, search: search.clone(), rows, visible: Vec::new() }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let view = view.clone();
        dialog.w(px(660.)).p_0().close_button(false).content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| {
        let handle = search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
}

impl Palette {
    /// Why a command cannot run from here, or `None` when it can.
    fn reason(&self, row: &Row, shell: &Shell, window: &Window, cx: &App) -> Option<String> {
        let window_model = shell.model.window(self.window);
        let has_tab = window_model.is_some_and(|w| !w.is_empty());
        if row.id.starts_with("terminal::") && !has_tab {
            return Some(t!("palette-no-terminal"));
        }
        let needs_tab = matches!(
            row.id,
            "workspace::CloseTab"
                | "workspace::DetachTab"
                | "workspace::MoveTabLeft"
                | "workspace::MoveTabRight"
                | "workspace::NextTab"
                | "workspace::PreviousTab"
                | "workspace::MoveTabToPane"
                | "workspace::MoveTabToWindow"
        );
        if needs_tab && !has_tab {
            return Some(t!("palette-no-tab"));
        }
        let spawns = matches!(row.id, "workspace::NewTerminal" | "workspace::SplitRight" | "workspace::SplitDown" | "workspace::NewWindow");
        if spawns && shell.client(cx).is_none() {
            return Some(t!("palette-disconnected"));
        }
        match cx.build_action(row.id, row.args.clone()) {
            Ok(action) if window.is_action_available_in(action.as_ref(), &self.origin) => None,
            _ => Some(t!("palette-unavailable")),
        }
    }

    /// The key that runs this command from where the palette was opened.
    fn shortcut(&self, row: &Row, window: &Window, cx: &App) -> String {
        cx.build_action(row.id, row.args.clone())
            .ok()
            .and_then(|action| window.highest_precedence_binding_for_action_in(action.as_ref(), &self.origin))
            .map(|binding| binding.keystrokes().iter().map(ToString::to_string).collect::<Vec<_>>().join(" "))
            .unwrap_or_default()
    }

    fn confirm(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.visible.get(index).and_then(|index| self.rows.get(*index)).cloned() else { return };
        let shell = shell::shell(cx);
        if self.reason(&row, shell.read(cx), window, cx).is_some() {
            return;
        }
        let Ok(action) = cx.build_action(row.id, row.args.clone()) else { return };
        let recent = &mut cx.default_global::<RecentCommands>().0;
        recent.retain(|id| *id != row.identity());
        recent.insert(0, row.identity());
        window.close_dialog(cx);
        let origin = self.origin.clone();
        window.defer(cx, move |window, cx| {
            window.focus(&origin, cx);
            window.dispatch_action(action, cx);
        });
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).query(cx);
        let mut matches: Vec<(usize, usize)> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                let exact = query.trim().eq_ignore_ascii_case(row.id);
                fuzzy_score(&query, &format!("{} {}", row.label, row.id)).map(|score| (index, if exact { 0 } else { score + 1 }))
            })
            .collect();
        matches.sort_by_key(|(_, score)| *score);
        self.visible = matches.iter().map(|(index, _)| *index).collect();
        let shell = shell::shell(cx);
        let items: Vec<CommandItem> = self
            .visible
            .iter()
            .map(|index| {
                let row = &self.rows[*index];
                let label = SharedString::from(row.label.clone());
                let reason = self.reason(row, shell.read(cx), window, cx);
                let shortcut = SharedString::from(self.shortcut(row, window, cx));
                let detail = SharedString::from(reason.clone().unwrap_or_else(|| row.id.to_string()));
                CommandItem::new().label(label.clone()).disabled(reason.is_some()).child(move |_, cx| {
                    v_flex()
                        .w_full()
                        .gap(px(3.))
                        .child(
                            h_flex()
                                .w_full()
                                .gap(px(16.))
                                .child(div().flex_1().child(label.clone()))
                                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(shortcut.clone())),
                        )
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(detail.clone()))
                })
            })
            .collect();
        let owner = cx.weak_entity();
        div().key_context("CommandPalette").child(
            Command::new(&self.search)
                .bordered(false)
                .filterable(false)
                .placeholder(t!("palette-placeholder"))
                .max_h(px(420.))
                .items(items)
                .empty(|_, _, _| div().p_4().child(t!("palette-empty")))
                .on_query(|_, window, _| window.refresh())
                .on_confirm(move |index, window, cx| {
                    let _ = owner.update(cx, |this, cx| this.confirm(index.row, window, cx));
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::fuzzy_score;

    #[test]
    fn fuzzy_search_takes_abbreviations_and_words_in_any_order() {
        assert!(fuzzy_score("splrt", "Split right workspace::SplitRight").is_some());
        assert!(fuzzy_score("tmp build", "build /tmp/project").is_some());
        assert!(fuzzy_score("absent", "Split right").is_none());
        assert!(fuzzy_score("", "anything").is_some());
        assert!(fuzzy_score("фл", "Файл").is_some());
    }
}
