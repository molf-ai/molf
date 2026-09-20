//! Commands retain the focus context from before the modal opened (K12).
//! The registry owns labels and arguments; the dock and terminal still own
//! execution. A palette selection dispatches the same action as a shortcut.

use gpui::{App, AppContext as _, Context, Entity, FocusHandle, Global, Focusable as _, Render, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _, command::{Command, CommandItem, CommandState}, h_flex, v_flex};
use serde_json::Value;
use molf_keymap::{COMMANDS, Source, Status};
use crate::{i18n, t, themes};
use super::{state::WindowId, workspace::Workspace};

#[derive(Clone)]
struct Row {
    id: &'static str,
    args: Option<Value>,
    label: String,
}

impl Row {
    fn identity(&self) -> String { format!("{}:{:?}", self.id, self.args) }
}

#[derive(Default)]
struct RecentCommands(Vec<String>);
impl Global for RecentCommands {}

struct Palette {
    workspace: Entity<Workspace>,
    window: WindowId,
    origin: FocusHandle,
    search: Entity<CommandState>,
    rows: Vec<Row>,
    visible: Vec<usize>,
    _subscription: Subscription,
}

/// A small subsequence matcher, shared with the session switcher. Matching
/// case-folded copies never changes the labels that are displayed (L4).
/// Whitespace-separated terms may match different fields in any order.
pub(super) fn fuzzy_score(query: &str, text: &str) -> Option<usize> {
    let hay: Vec<char> = text.to_lowercase().chars().collect();
    let mut total = 0;
    for word in query.to_lowercase().split_whitespace() {
        let mut offset = 0;
        let mut last = None;
        for needle in word.chars() {
            let at = offset + hay[offset..].iter().position(|c| *c == needle)?;
            total += match last { Some(previous) => at - previous - 1, None => at };
            last = Some(at);
            offset = at + 1;
        }
    }
    Some(total)
}

pub fn open(workspace: Entity<Workspace>, id: WindowId, fallback: FocusHandle, window: &mut Window, cx: &mut App) {
    let origin = window.focused(cx).unwrap_or(fallback);
    let search = cx.new(|cx| CommandState::new(window, cx));
    let mut rows: Vec<Row> = COMMANDS.iter().filter(|spec| spec.palette).flat_map(|spec| {
        spec.invocations().into_iter().map(|invocation| Row { id: spec.id, args: invocation.args, label: i18n::label(invocation.label) })
    }).collect();
    for (name, _) in themes::available(cx) {
        rows.push(Row { id: "appearance::SelectTheme", args: Some(serde_json::json!({ "name": name.as_ref() })), label: t!("cmd-appearance-select-theme", name = name.as_ref()) });
    }
    let recent = &cx.default_global::<RecentCommands>().0;
    rows.sort_by_key(|row| (recent.iter().position(|id| *id == row.identity()).unwrap_or(usize::MAX), row.label.clone()));
    let view = cx.new(|cx| {
        let subscription = cx.observe(&workspace, |_, _, cx| cx.notify());
        Palette { workspace, window: id, origin, search: search.clone(), rows, visible: Vec::new(), _subscription: subscription }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let view = view.clone();
        dialog.w(px(660.)).p_0().close_button(false).content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| search.focus_handle(cx).focus(window, cx));
}

impl Palette {
    fn reason(&self, row: &Row, window: &Window, cx: &App) -> Option<String> {
        let ws = self.workspace.read(cx);
        let active = ws.windows.get(&self.window).and_then(|r| r.active_tab).and_then(|t| ws.tabs.get(&t));
        let session = active.and_then(|t| t.session()).and_then(|s| ws.session(s));
        let capability = match row.id {
            "git::Stage" | "git::Unstage" => Some("git.stage"),
            "git::Commit" => Some("git.commit"),
            id if id.starts_with("git::") => Some("git.status"),
            _ => None,
        };
        if let Some(capability) = capability {
            let client = ws.client(cx);
            if !client.as_ref().is_some_and(|client| client.can(capability)) {
                return Some(t!("palette-capability-missing", capability = capability));
            }
        }
        if row.id.starts_with("terminal::") && session.is_none() || row.id == "projects::MoveSession" && session.is_none() {
            return Some(t!("palette-no-session"));
        }
        if row.id == "terminal::RestartSession" && session.is_some_and(|s| s.lifecycle.is_running()) {
            return Some(t!("palette-session-running"));
        }
        if matches!(row.id, "workspace::CloseTab" | "workspace::DetachTab" | "workspace::MoveTabLeft" | "workspace::MoveTabRight" | "workspace::NextTab" | "workspace::PreviousTab" | "workspace::MoveTabToPane") && active.is_none() {
            return Some(t!("palette-no-tab"));
        }
        if matches!(row.id, "workspace::NewTerminal" | "workspace::SplitRight" | "workspace::SplitDown" | "workspace::OpenWindow" | "workspace::NewProject") && ws.client(cx).is_none() {
            return Some(t!("palette-disconnected"));
        }
        match cx.build_action(row.id, row.args.clone()) {
            Ok(action) if window.is_action_available_in(action.as_ref(), &self.origin) => None,
            _ => Some(t!("palette-context-unavailable")),
        }
    }

    fn shortcut(&self, row: &Row, window: &Window, cx: &App) -> String {
        let ws = self.workspace.read(cx);
        let effective = cx.build_action(row.id, row.args.clone()).ok()
            .and_then(|action| window.highest_precedence_binding_for_action_in(action.as_ref(), &self.origin));
        if let Some(binding) = effective {
            let keys = binding.keystrokes().iter().map(ToString::to_string).collect::<Vec<_>>().join(" ");
            let source = if binding.meta().is_some_and(|meta| meta.0 == 0) { t!("binding-source-user") } else { t!("binding-source-default") };
            return t!("palette-shortcut", keys = keys, source = source);
        }
        ws.keymap.loaded().bindings.iter().rev().find(|binding| binding.status == Status::Active && binding.command.as_deref() == Some(row.id) && binding.args == row.args)
            .map(|binding| {
                let source = match &binding.source {
                    Source::User => t!("binding-source-user"),
                    Source::Plugin(id) => t!("binding-source-plugin", name = id.as_str()),
                    _ => t!("binding-source-default"),
                };
                t!("palette-shortcut", keys = binding.keystrokes.as_str(), source = source)
            }).unwrap_or_default()
    }

    fn confirm(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.visible.get(index).and_then(|index| self.rows.get(*index)) else { return };
        if self.reason(row, window, cx).is_some() { return; }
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
        let mut matches: Vec<_> = self.rows.iter().enumerate().filter_map(|(index, row)| {
            fuzzy_score(&query, &format!("{} {}", row.label, row.id)).map(|score| (index, if query.trim().eq_ignore_ascii_case(row.id) { 0 } else { score + 1 }))
        }).collect();
        matches.sort_by_key(|(_, score)| *score);
        self.visible = matches.iter().map(|(index, _)| *index).collect();
        let items: Vec<_> = self.visible.iter().map(|index| {
            let row = &self.rows[*index];
            let label = SharedString::from(row.label.clone());
            let id = row.id;
            let reason = self.reason(row, window, cx);
            let shortcut = SharedString::from(self.shortcut(row, window, cx));
            CommandItem::new().label(label.clone()).disabled(reason.is_some()).child(move |_, cx| {
                v_flex().w_full().gap(px(3.)).child(
                    h_flex().w_full().gap(px(16.)).child(div().flex_1().child(label.clone())).child(div().text_xs().text_color(cx.theme().muted_foreground).child(shortcut.clone()))
                ).child(div().text_xs().text_color(cx.theme().muted_foreground).child(SharedString::from(reason.clone().unwrap_or_else(|| id.to_string()))))
            })
        }).collect();
        let owner = cx.weak_entity();
        div().key_context("CommandPalette").child(
            Command::new(&self.search).bordered(false).filterable(false).placeholder(t!("palette-placeholder")).max_h(px(420.)).items(items)
                .empty(|_, _, _| div().p_4().child(t!("palette-empty")))
                .on_query(cx.listener(|_, _, _, cx| cx.notify()))
                .on_confirm(move |index, window, cx| { let _ = owner.update(cx, |this, cx| this.confirm(index.row, window, cx)); })
        )
    }
}

#[cfg(test)]
mod tests {
    use super::fuzzy_score;

    #[test]
    fn fuzzy_search_accepts_abbreviations_and_terms_in_different_fields() {
        assert!(fuzzy_score("splrt", "Split right workspace::SplitRight").is_some());
        assert!(fuzzy_score("branch session", "session name /tmp/project branch").is_some());
        assert!(fuzzy_score("absent", "Split right").is_none());
        assert!(fuzzy_score("", "anything").is_some());
        assert!(fuzzy_score("фл", "Файл").is_some());
    }
}
