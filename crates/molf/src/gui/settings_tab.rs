//! Settings are a normal workspace tab; edits keep the file owner's revision.
mod row;

use gpui::{App, AppContext as _, Context, Entity, FocusHandle, Focusable, Render, SharedString, Subscription, Window, div, prelude::*};
use gpui_component::{ActiveTheme as _, Sizable as _, button::Button, h_flex, input::{Input, InputEvent, InputState}, v_flex};
use super::{dock_skin::TabInfo, workspace::Workspace};
use crate::t;
use row::{SettingRow, fields};

pub struct SettingsTab {
    workspace: Entity<Workspace>,
    search: Entity<InputState>,
    rows: Vec<Entity<SettingRow>>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsTab {
    pub fn new(workspace: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("settings-search")));
        let subscriptions = vec![cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()), cx.observe(&workspace, |_, _, cx| cx.notify())];
        let rows = fields().into_iter().map(|field| cx.new(|cx| SettingRow::new(workspace.clone(), field, window, cx))).collect();
        Self { workspace, search, rows, _subscriptions: subscriptions }
    }

    pub fn describe(&self, _: &App) -> TabInfo {
        TabInfo { label: SharedString::from(t!("settings-title")), tooltip: None, color: None, agent: None, bell: false, dimmed: false }
    }
}

impl Focusable for SettingsTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle { self.search.focus_handle(cx) }
}

impl Render for SettingsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_lowercase();
        let ws = self.workspace.read(cx);
        let mut problems = ws.config_problems.clone();
        if let Some(snapshot) = &ws.daemon_settings {
            problems.extend(snapshot.problems.iter().map(|p| t!("settings-problem-location", file = snapshot.path.as_str(), line = p.line, column = p.column, message = p.message.as_str())));
        }
        let local_path = ws.dirs.settings_file();
        let service_path = ws.daemon_settings.as_ref().map(|s| std::path::PathBuf::from(&s.path));
        let mut body = v_flex().gap_3();
        let mut previous = None;
        for row in &self.rows {
            let field = &row.read(cx).field;
            if !format!("{} {} {}", field.label, field.key, section(field.section)).to_lowercase().contains(query.as_str()) { continue; }
            if previous != Some(field.section) {
                body = body.child(div().pt_4().text_lg().child(section(field.section)));
                previous = Some(field.section);
            }
            body = body.child(row.clone());
        }
        v_flex().id("settings-tab").size_full().key_context("SettingsWindow").p_4().gap_3()
            .child(h_flex().gap_3().child(div().flex_1().child(Input::new(&self.search)))
                .child(Button::new("open-local").small().label(t!("cmd-settings-open-file")).on_click(move |_, _, cx| super::window::open_config_file(&local_path, "{}\n", cx)))
                .when_some(service_path, |bar, path| bar.child(Button::new("open-service").small().label(t!("settings-open-daemon")).on_click(move |_, _, cx| super::window::open_config_file(&path, "{}\n", cx)))))
            .children(problems.into_iter().map(|problem| div().text_sm().text_color(cx.theme().warning).child(problem)))
            .child(div().id("settings-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
            .child(div().w_full().whitespace_normal().text_xs().text_color(cx.theme().muted_foreground).child(t!("settings-edit-help")))
    }
}

fn section(index: usize) -> String {
    match index {
        0 => t!("settings-section-appearance"), 1 => t!("settings-section-terminal"),
        2 => t!("settings-section-viewer"), 3 => t!("settings-section-workspace"),
        4 => t!("settings-section-agent"), _ => t!("settings-section-daemon"),
    }
}
