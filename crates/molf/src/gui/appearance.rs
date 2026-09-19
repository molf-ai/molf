//! Theme and mode are settings, so choosing one from a menu is an edit of
//! `settings.json` like any other (S14): written through the CST, comments
//! kept, and applied live.

use gpui::{App, Entity, Window};
use molf_keymap::registry::AppearanceMode;
use molf_settings::Edit;
use serde_json::json;

use super::workspace::{Notice, Workspace};
use crate::themes;

fn apply(workspace: &Entity<Workspace>, edits: Vec<Edit>, window: &mut Window, cx: &mut App) {
    let appearance = window.appearance();
    workspace.update(cx, |ws, cx| {
        let revision = ws.settings.snapshot().revision.clone();
        match ws.settings.apply(&revision, &edits) {
            Ok(_) => {
                themes::apply(&ws.settings.settings().appearance, appearance, cx);
                ws.settings_changed(cx);
            }
            // Not saved is never shown as saved (S10).
            Err(error) => cx.emit(Notice(crate::errors::describe_settings(&error))),
        }
    });
}

pub fn select_theme(workspace: &Entity<Workspace>, name: &str, window: &mut Window, cx: &mut App) {
    // A theme belongs to the mode it was made for: choosing a dark theme sets
    // the dark slot, and the light one stays what it was.
    let dark = themes::available(cx).iter().find(|(n, _)| n.as_ref() == name).is_some_and(|(_, mode)| mode.is_dark());
    let key = if dark { "dark" } else { "light" };
    apply(workspace, vec![Edit::Set { path: vec!["appearance".into(), key.into()], value: json!(name) }], window, cx);
}

pub fn select_mode(workspace: &Entity<Workspace>, mode: AppearanceMode, window: &mut Window, cx: &mut App) {
    let value = match mode {
        AppearanceMode::System => "system",
        AppearanceMode::Light => "light",
        AppearanceMode::Dark => "dark",
    };
    apply(workspace, vec![Edit::Set { path: vec!["appearance".into(), "mode".into()], value: json!(value) }], window, cx);
}
