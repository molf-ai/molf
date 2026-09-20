//! Theme and mode are settings, so choosing one from a menu is an edit of
//! `settings.json` like any other (S14): written through the CST, comments
//! kept, and applied live.

use gpui::{App, Entity, Window};
use molf_keymap::registry::AppearanceMode;
use molf_settings::Edit;
use serde_json::json;

use super::workspace::{Notice, Workspace};
use crate::themes;

fn apply(workspace: &Entity<Workspace>, edits: Vec<Edit>, _window: &mut Window, cx: &mut App) {
    workspace.update(cx, |ws, cx| {
        let revision = ws.settings.snapshot().revision.clone();
        match ws.settings.apply(&revision, &edits) {
            Ok(_) => {
                ws.apply_config(true, cx);
            }
            // Not saved is never shown as saved (S10).
            Err(error) => cx.emit(Notice(crate::errors::describe_settings(&error))),
        }
    });
}

pub fn select_theme(workspace: &Entity<Workspace>, name: &str, window: &mut Window, cx: &mut App) {
    // Choosing a named theme must make it visible immediately, including
    // when it belongs to the other mode. Keep that mode's other slot intact.
    let available = themes::available(cx);
    let Some((_, mode)) = available.iter().find(|(n, _)| n.as_ref() == name) else { return };
    let dark = mode.is_dark();
    let key = if dark { "dark" } else { "light" };
    apply(workspace, vec![
        Edit::Set { path: vec!["appearance".into(), key.into()], value: json!(name) },
        Edit::Set { path: vec!["appearance".into(), "mode".into()], value: json!(key) },
    ], window, cx);
}

pub fn select_mode(workspace: &Entity<Workspace>, mode: AppearanceMode, window: &mut Window, cx: &mut App) {
    let value = match mode {
        AppearanceMode::System => "system",
        AppearanceMode::Light => "light",
        AppearanceMode::Dark => "dark",
    };
    apply(workspace, vec![Edit::Set { path: vec!["appearance".into(), "mode".into()], value: json!(value) }], window, cx);
}
