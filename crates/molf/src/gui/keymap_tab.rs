//! Keyboard shortcuts use the same registry and layered loader as dispatch.
mod recorder;

use gpui::{App, AppContext as _, Context, Entity, FocusHandle, Focusable, Render, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, Sizable as _, button::Button, h_flex, input::{Input, InputEvent, InputState}, v_flex};
use molf_keymap::{Args, ArgType, Binding, Change, COMMANDS, Source, Status};
use serde_json::{Value, json};
use super::{dock_skin::TabInfo, workspace::Workspace};
use crate::{i18n, t};

#[derive(Clone)]
struct Row {
    command: &'static str,
    args: Option<Value>,
    context: Option<String>,
    binding: Option<Binding>,
    label: String,
    conflict: bool,
}

pub struct KeymapTab {
    workspace: Entity<Workspace>,
    search: Entity<InputState>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl KeymapTab {
    pub fn new(workspace: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("keymap-search")));
        let subscriptions = vec![cx.observe(&workspace, |_, _, cx| cx.notify()), cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify())];
        Self { workspace, search, error: None, _subscriptions: subscriptions }
    }
    pub fn describe(&self, _: &App) -> TabInfo {
        TabInfo { label: SharedString::from(t!("keymap-title")), tooltip: None, color: None, agent: None, bell: false, dimmed: false }
    }
    fn change(&mut self, changes: Vec<Change>, cx: &mut Context<Self>) {
        let revision = self.workspace.read(cx).keymap.revision().to_owned();
        self.error = apply(&self.workspace, &revision, &changes, cx).err();
        cx.notify();
    }
    fn reset(&mut self, row: &Row, cx: &mut Context<Self>) {
        let loaded = self.workspace.read(cx).keymap.loaded();
        let changes = reset_changes(row, loaded);
        self.change(changes, cx);
    }
}

fn apply(workspace: &Entity<Workspace>, revision: &str, changes: &[Change], cx: &mut App) -> Result<(), String> {
    workspace.update(cx, |ws, cx| {
        let result = ws.keymap.apply(revision, changes).map(|_| ()).map_err(|error| match error {
            molf_keymap::ApplyError::Conflict => t!("settings-conflict"),
            molf_keymap::ApplyError::Broken(p) => t!("settings-broken", line = p.line, column = p.column),
            molf_keymap::ApplyError::Io(_) => t!("settings-write-failed"),
            _ => t!("keymap-invalid"),
        });
        ws.apply_config(false, cx);
        result
    })
}

fn reset_changes(row: &Row, loaded: &molf_keymap::Loaded) -> Vec<Change> {
    let mut changes = Vec::new();
    for binding in &loaded.bindings {
        if binding.command.as_deref() != Some(row.command) || binding.args != row.args || binding.context != row.context { continue; }
        if binding.source == Source::User {
            changes.push(Change::ResetValue { context: binding.context.clone(), keystrokes: binding.written.clone(), command: binding.command.clone(), args: binding.args.clone() });
        } else if binding.source.is_shipped() {
            if loaded.bindings.iter().any(|b| b.source == Source::User && b.context == binding.context && b.keystrokes == binding.keystrokes && b.command.is_none()) {
                changes.push(Change::ResetValue { context: binding.context.clone(), keystrokes: binding.written.clone(), command: None, args: None });
            }
        }
    }
    changes
}

fn source(source: &Source) -> String {
    match source { Source::User => t!("binding-source-user"), Source::Plugin(name) => t!("binding-source-plugin", name = name.as_str()), _ => t!("binding-source-default") }
}

fn label(spec: &molf_keymap::CommandSpec, args: Option<&Value>) -> String {
    match spec.id {
        "workspace::ActivateTab" => t!("cmd-workspace-activate-tab", n = args.and_then(Value::as_u64).unwrap_or(1)),
        "appearance::SelectTheme" => t!("cmd-appearance-select-theme", name = args.and_then(|args| args.get("name")).and_then(Value::as_str).unwrap_or("Default Dark")),
        _ => i18n::label(spec.label.key_for(args).unwrap_or(spec.label.keys()[0])),
    }
}

fn default_args(args: &Args) -> Option<Value> {
    let value = |kind: &ArgType| match kind { ArgType::Number => json!(1), ArgType::String => json!(""), ArgType::Choice(values) => json!(values[0]) };
    match args {
        Args::None => None,
        Args::Value(_, kind) => Some(value(kind)),
        Args::Fields(fields) => Some(Value::Object(fields.iter().map(|(name, kind)| (name.to_string(), value(kind))).collect())),
    }
}

fn rows(loaded: &molf_keymap::Loaded) -> Vec<Row> {
    let mut rows = Vec::new();
    for spec in COMMANDS {
        let mut variants: Vec<Option<Value>> = spec.invocations().into_iter().map(|inv| inv.args).collect();
        for (index, binding) in loaded.bindings.iter().enumerate().filter(|(_, b)| b.command.as_deref() == Some(spec.id)) {
            variants.retain(|args| *args != binding.args);
            rows.push(Row { command: spec.id, args: binding.args.clone(), context: binding.context.clone(), label: label(spec, binding.args.as_ref()), binding: Some(binding.clone()), conflict: loaded.conflicts_of(index).next().is_some() });
        }
        if !rows.iter().any(|row| row.command == spec.id) && variants.is_empty() { variants.push(if spec.id == "appearance::SelectTheme" { Some(json!({"name":"Default Dark"})) } else { default_args(&spec.args) }); }
        for args in variants {
            rows.push(Row { command: spec.id, label: label(spec, args.as_ref()), args, context: spec.context.map(str::to_owned), binding: None, conflict: false });
        }
    }
    rows.sort_by_key(|row| (row.label.clone(), row.command, row.binding.as_ref().map(|b| b.keystrokes.clone())));
    rows
}

impl Focusable for KeymapTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle { self.search.focus_handle(cx) }
}

impl Render for KeymapTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ws = self.workspace.read(cx);
        let loaded = ws.keymap.loaded();
        let query = self.search.read(cx).value().to_lowercase();
        let rows: Vec<_> = rows(loaded).into_iter().filter(|row| {
            let text = format!("{} {} {}", row.label, row.command, row.binding.as_ref().map(|b| b.keystrokes.as_str()).unwrap_or(""));
            query.split_whitespace().all(|part| text.to_lowercase().contains(part))
        }).collect();
        let path = ws.dirs.keymap_file();
        let problems = ws.config_problems.clone();
        let unbound = loaded.bindings.iter().filter(|b| b.source == Source::User && b.command.is_none())
            .filter(|b| query.is_empty() || b.keystrokes.to_lowercase().contains(&query)).cloned().enumerate().map(|(index, binding)| {
                let context = binding.context.clone().unwrap_or_else(|| t!("keymap-context-global"));
                h_flex().id(("unbound", index)).p_3().gap_3().child(div().flex_1().child(t!("keymap-disabled-key", keys = binding.keystrokes.as_str(), context = context.as_str())))
                    .child(Button::new("restore").small().label(t!("settings-reset")).on_click(cx.listener(move |this, _, _, cx| this.change(vec![Change::ResetValue { context: binding.context.clone(), keystrokes: binding.written.clone(), command: None, args: None }], cx))))
            }).collect::<Vec<_>>();
        let body = rows.into_iter().enumerate().map(|(index, row)| {
            let key = row.binding.as_ref().map(|b| b.keystrokes.clone()).unwrap_or_else(|| t!("keymap-not-bound"));
            let origin = row.binding.as_ref().map(|b| source(&b.source)).unwrap_or_else(|| t!("keymap-no-source"));
            let context = row.context.clone().unwrap_or_else(|| t!("keymap-context-global"));
            let status = match row.binding.as_ref().map(|b| b.status) {
                Some(Status::Unbound) => Some(t!("keymap-status-unbound")),
                Some(Status::Overridden) => Some(t!("keymap-status-overridden")), _ => None,
            };
            let can_reset = !reset_changes(&row, loaded).is_empty();
            let can_unbind = row.binding.as_ref().is_some_and(|b| b.status == Status::Active);
            let record_row = row.clone(); let reset_row = row.clone(); let unbind_row = row.clone();
            v_flex().id(index).p_3().gap_2().border_b_1().border_color(cx.theme().border)
                .child(h_flex().gap_3().items_center()
                    .child(v_flex().flex_1().gap_1().child(row.label)
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(row.command))
                        .when_some(row.args, |view, args| view.child(div().text_xs().child(args.to_string()))))
                    .child(Button::new("record").w(px(160.)).label(key).on_click(cx.listener(move |this, _, window, cx| recorder::open(this.workspace.clone(), record_row.clone(), window, cx))))
                    .child(v_flex().w(px(150.)).text_xs().gap_1().child(context).child(origin))
                    .child(Button::new("unbind").small().label(t!("keymap-unbind")).disabled(!can_unbind).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(binding) = &unbind_row.binding { this.change(vec![Change::Unbind { context: binding.context.clone(), keystrokes: binding.written.clone() }], cx); }
                    })))
                    .child(Button::new("reset").small().label(t!("settings-reset")).disabled(!can_reset).on_click(cx.listener(move |this, _, _, cx| this.reset(&reset_row, cx)))))
                .when_some(status, |view, status| view.child(div().text_xs().text_color(cx.theme().muted_foreground).child(status)))
                .when(row.conflict, |view| view.child(div().text_sm().text_color(cx.theme().warning).child(t!("keymap-conflict-row"))))
        }).collect::<Vec<_>>();
        v_flex().id("keymap-tab").key_context("KeymapWindow").size_full().p_4().gap_3()
            .child(h_flex().gap_3().child(div().flex_1().child(Input::new(&self.search)))
                .child(Button::new("open-file").small().label(t!("cmd-keymap-open-file")).on_click(move |_, _, cx| super::window::open_config_file(&path, molf_keymap::edit::NEW_FILE, cx))))
            .children(problems.into_iter().map(|p| div().text_sm().text_color(cx.theme().warning).child(p)))
            .when_some(self.error.clone(), |view, error| view.child(div().text_sm().text_color(cx.theme().danger).child(error)))
            .child(div().id("keymap-scroll").flex_1().min_h_0().overflow_y_scroll().child(v_flex().children(unbound).children(body)))
            .child(div().text_xs().child(t!("keymap-help")))
    }
}
use gpui_component::Disableable as _;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_registered_command_is_shown_even_without_a_default_binding() {
        let loaded = molf_keymap::load(molf_keymap::Platform::Linux, None);
        let rows = rows(&loaded);
        for spec in COMMANDS { assert!(rows.iter().any(|row| row.command == spec.id), "{}", spec.id); }
    }
    #[test]
    fn reset_rebind_restores_the_default_without_touching_another_command() {
        let text = r#"{"bindings":[{"bindings":{"ctrl-shift-d":null,"ctrl-shift-x":"workspace::SplitRight"}},{"bindings":{"ctrl-shift-x":"workspace::SplitDown"}}]}"#;
        let loaded = molf_keymap::load(molf_keymap::Platform::Linux, Some(text));
        let row = rows(&loaded).into_iter().find(|row| row.command == "workspace::SplitRight" && row.binding.as_ref().is_some_and(|b| b.source == Source::User)).unwrap();
        let text = molf_keymap::edit::apply(text, molf_keymap::Platform::Linux, &reset_changes(&row, &loaded)).unwrap();
        let loaded = molf_keymap::load(molf_keymap::Platform::Linux, Some(&text));
        assert!(loaded.keys_for("workspace::SplitRight", None).any(|b| b.keystrokes == "ctrl-shift-d"));
        assert!(loaded.keys_for("workspace::SplitDown", None).any(|b| b.keystrokes == "ctrl-shift-x"));
    }
}
