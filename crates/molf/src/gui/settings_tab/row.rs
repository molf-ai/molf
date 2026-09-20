use gpui::{AppContext as _, Context, Entity, Render, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _, button::Button, h_flex, input::{Input, InputEvent, InputState}, menu::{DropdownMenu as _, PopupMenuItem}, switch::Switch, v_flex};
use molf_proto::{Call, CallResult, SettingsEdit};
use molf_settings::Edit;
use serde_json::{Value, json};
use crate::{t, themes};
use super::super::workspace::Workspace;

pub struct Field {
    pub section: usize,
    pub key: &'static str,
    pub label: String,
    service: bool,
    kind: Kind,
}

enum Kind { Bool, Text, Number, Shell, Choice(Vec<(String, String)>) }

pub struct SettingRow {
    workspace: Entity<Workspace>,
    pub field: Field,
    input: Entity<InputState>,
    revision: String,
    original: String,
    dirty: bool,
    pending: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl SettingRow {
    pub fn new(workspace: Entity<Workspace>, field: Field, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                match event {
                    InputEvent::Change => {
                        this.dirty = this.input.read(cx).value().as_ref() != this.original;
                    }
                    InputEvent::PressEnter { .. } | InputEvent::Blur if this.dirty && !this.pending => this.submit(cx),
                    _ => {}
                }
            }),
        ];
        Self { workspace, field, input, revision: String::new(), original: String::new(), dirty: false, pending: false, error: None, _subscriptions: subscriptions }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        let value = match &self.field.kind {
            Kind::Number => match serde_json::from_str::<Value>(&text) {
                Ok(value) if value.is_number() => value,
                _ => { self.error = Some(t!("settings-invalid")); cx.notify(); return; }
            },
            Kind::Shell if text.trim().is_empty() => Value::Null,
            _ => json!(text),
        };
        self.write(Some(value), cx);
    }

    fn write(&mut self, value: Option<Value>, cx: &mut Context<Self>) {
        if self.pending { return; }
        self.error = None;
        let path: Vec<String> = self.field.key.split('.').map(str::to_owned).collect();
        if self.field.service {
            let Some(client) = self.workspace.read(cx).client(cx) else { self.error = Some(t!("settings-service-offline")); cx.notify(); return; };
            let edit = match value { Some(value) => SettingsEdit::Set { path, value }, None => SettingsEdit::Reset { path } };
            let reply = client.request(Call::ConfigureDaemon { expected_revision: self.revision.clone(), patch: vec![edit] });
            self.pending = true;
            cx.spawn(async move |this, cx| {
                let result = reply.await;
                let _ = this.update(cx, |this, cx| {
                    this.pending = false;
                    match result {
                        Ok(CallResult::DaemonSettings(snapshot)) => {
                            this.dirty = false;
                            this.workspace.update(cx, |ws, cx| ws.daemon_settings_changed(snapshot, cx));
                        },
                        Ok(CallResult::Error(error)) => this.error = Some(crate::errors::describe(&error)),
                        _ => this.error = Some(t!("settings-write-failed")),
                    }
                    cx.notify();
                });
            }).detach();
        } else {
            let edit = match value { Some(value) => Edit::Set { path, value }, None => Edit::Reset { path } };
            let revision = self.revision.clone();
            let result = self.workspace.update(cx, |ws, cx| {
                let result = ws.settings.apply(&revision, &[edit]).map(|_| ());
                // A conflict refreshes the store too; the UI must show what
                // won without destroying the person's unsaved input.
                ws.apply_config(true, cx);
                result
            });
            match result {
                Ok(_) => self.dirty = false,
                Err(error) => self.error = Some(crate::errors::describe_settings(&error)),
            }
        }
        cx.notify();
    }
}

impl Render for SettingRow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ws = self.workspace.read(cx);
        let snapshot = if self.field.service {
            ws.daemon_settings.as_ref().map(|s| (&s.values, &s.revision, &s.overridden))
        } else {
            let s = ws.settings.snapshot(); Some((&s.values, &s.revision, &s.overridden))
        };
        let value = snapshot.and_then(|(values, _, _)| self.field.key.split('.').try_fold(values, |v, key| v.get(key))).cloned().unwrap_or(Value::Null);
        let saved_display = match &value { Value::String(text) => text.clone(), _ => value.to_string() };
        let custom = snapshot.is_some_and(|(_, _, overridden)| overridden.iter().any(|key| key == self.field.key));
        let available = snapshot.is_some() && (!self.field.service || ws.connected());
        if !self.dirty && !self.pending {
            self.revision = snapshot.map(|(_, revision, _)| revision.clone()).unwrap_or_default();
            self.original = match &value { Value::String(text) => text.clone(), Value::Null => String::new(), _ => value.to_string() };
            if self.input.read(cx).value().as_ref() != self.original {
                self.input.update(cx, |input, cx| input.set_value(self.original.clone(), window, cx));
            }
        }
        let disabled = !available || self.pending;
        let owner = cx.weak_entity();
        let control = match &self.field.kind {
            Kind::Bool => Switch::new("value").checked(value.as_bool().unwrap_or(false)).disabled(disabled)
                .on_click(cx.listener(|this, checked, _, cx| this.write(Some(json!(*checked)), cx))).into_any_element(),
            Kind::Choice(options) => {
                let mut options = options.clone();
                if self.field.key == "appearance.light" || self.field.key == "appearance.dark" {
                    let dark = self.field.key == "appearance.dark";
                    options = themes::available(cx).into_iter().filter(|(_, mode)| mode.is_dark() == dark).map(|(name, _)| (name.to_string(), name.to_string())).collect();
                }
                let current = value.as_str().unwrap_or("").to_owned();
                let label = options.iter().find(|(id, _)| *id == current).map(|(_, label)| label.clone()).unwrap_or_else(|| current.clone());
                Button::new("choice").label(label).disabled(disabled).dropdown_menu(move |mut menu, _, _| {
                    for (id, label) in &options {
                        let (owner, id) = (owner.clone(), id.clone());
                        let checked = current == id;
                        menu = menu.item(PopupMenuItem::new(label.clone()).checked(checked).on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| this.write(Some(json!(id)), cx));
                        }));
                    }
                    menu.scrollable(true).max_h(px(350.))
                }).into_any_element()
            },
            _ => Input::new(&self.input).aria_label(self.field.label.clone()).disabled(disabled).into_any_element(),
        };
        let row = h_flex().gap_3().items_center()
            .child(v_flex().flex_1().gap_1().child(self.field.label.clone())
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(SharedString::from(self.field.key)))
                .child(h_flex().gap_2().text_xs().text_color(cx.theme().muted_foreground)
                    .child(if self.field.service { t!("settings-owner-service") } else { t!("settings-owner-local") })
                    .child(if custom { t!("settings-source-custom") } else { t!("settings-source-default") })))
            .child(div().w(px(240.)).child(control))
            .child(Button::new("reset").small().label(t!("settings-reset")).disabled(disabled || !custom)
                .on_click(cx.listener(|this, _, _, cx| { this.dirty = false; this.write(None, cx); })));
        v_flex().p_3().gap_2().border_1().border_color(cx.theme().border).rounded_md().child(row)
            .when(self.field.key == "terminal.shell", |row| row.child(div().text_xs().whitespace_normal().child(t!("settings-shell-help"))))
            .when_some(self.error.clone(), |row, error| row.child(div().text_sm().text_color(cx.theme().danger).child(error)))
            .when(self.dirty && self.error.is_some(), |row| row.child(div().text_xs().child(t!("settings-current-value", value = saved_display.as_str()))))
            .when(self.dirty, |row| row.child(Button::new("discard").small().label(t!("settings-discard-draft"))
                .on_click(cx.listener(|this, _, _, cx| { this.dirty = false; this.error = None; cx.notify(); }))))
            .when(self.pending, |row| row.child(div().text_xs().child(t!("settings-saving"))))
            .when(!available, |row| row.child(div().text_xs().child(t!("settings-service-offline"))))
    }
}

pub fn fields() -> Vec<Field> {
    let mut fields = Vec::new();
    macro_rules! field {
        ($section:expr, $service:expr, $key:literal, $label:expr, $kind:expr) => {
            fields.push(Field { section: $section, service: $service, key: $key, label: $label, kind: $kind });
        }
    }
    field!(0, false, "appearance.mode", t!("settings-mode"), Kind::Choice(vec![("system".into(), t!("theme-mode-system")), ("light".into(), t!("theme-mode-light")), ("dark".into(), t!("theme-mode-dark"))]));
    field!(0, false, "appearance.light", t!("settings-light-theme"), Kind::Choice(vec![]));
    field!(0, false, "appearance.dark", t!("settings-dark-theme"), Kind::Choice(vec![]));
    field!(0, false, "appearance.language", t!("settings-language"), Kind::Text);
    field!(1, false, "terminal.font_family", t!("settings-font-family"), Kind::Text);
    field!(1, false, "terminal.font_size", t!("settings-font-size"), Kind::Number);
    field!(1, false, "terminal.confirm_multiline_paste", t!("settings-confirm-paste"), Kind::Bool);
    #[cfg(target_os = "linux")]
    field!(1, false, "terminal.primary_selection", t!("settings-primary-selection"), Kind::Bool);
    field!(1, false, "terminal.bell", t!("settings-bell"), Kind::Choice(vec![("visual".into(), t!("settings-bell-visual")), ("none".into(), t!("settings-bell-none"))]));
    field!(1, false, "terminal.cursor", t!("settings-cursor"), Kind::Choice(vec![("block".into(), t!("settings-cursor-block")), ("bar".into(), t!("settings-cursor-bar")), ("underline".into(), t!("settings-cursor-underline"))]));
    field!(1, true, "terminal.shell", t!("settings-shell"), Kind::Shell);
    field!(1, true, "terminal.scrollback", t!("settings-scrollback"), Kind::Number);
    field!(1, true, "terminal.shell_integration", t!("settings-shell-integration"), Kind::Bool);
    field!(2, false, "viewer.font_family", t!("settings-font-family"), Kind::Text);
    field!(2, false, "viewer.font_size", t!("settings-font-size"), Kind::Number);
    field!(2, false, "viewer.wrap", t!("settings-wrap"), Kind::Bool);
    field!(3, false, "files.icons", t!("settings-file-icons"), Kind::Bool);
    field!(3, false, "files.show_hidden", t!("settings-hidden-files"), Kind::Bool);
    field!(3, true, "projects.names_from_prompt", t!("settings-prompt-names"), Kind::Bool);
    field!(4, false, "agent.notify", t!("settings-agent-notify"), Kind::Choice(vec![("waiting".into(), t!("settings-notify-waiting")), ("done".into(), t!("settings-notify-done")), ("never".into(), t!("settings-notify-never"))]));
    field!(5, true, "idle_exit_seconds", t!("settings-idle-exit"), Kind::Number);
    fields
}
