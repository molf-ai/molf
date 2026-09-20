//! GUI-owned configuration: one directory watch, applied on the UI thread.

use futures::{StreamExt as _, channel::mpsc};
use gpui::Context;
use molf_settings::{Content, watch::{Watch, DEBOUNCE}};

use super::workspace::Workspace;
use crate::{i18n, themes};

impl Workspace {
    pub(super) fn watch_config(&mut self, cx: &mut Context<Self>) {
        let (sender, mut events) = mpsc::unbounded();
        match Watch::start(&self.dirs.config, &["settings.json", "keymap.json"], DEBOUNCE, move |name, content| {
            let _ = sender.unbounded_send((name.to_owned(), content));
        }) {
            Ok(watch) => self.config_watch = Some(watch),
            Err(error) => self.problems.push(crate::t!("config-watch-failed", reason = error.to_string())),
        }
        // Close the gap between opening the stores and installing the watch.
        // The initial watch baseline deliberately does not emit an event.
        self.settings.reload();
        self.keymap.reload();
        self.apply_config(true, cx);
        cx.spawn(async move |this, cx| {
            while let Some((name, content)) = events.next().await {
                if this.update(cx, |ws, cx| ws.config_changed(&name, content, cx)).is_err() {
                    break;
                }
            }
        }).detach();
    }

    fn config_changed(&mut self, name: &str, content: Content, cx: &mut Context<Self>) {
        let changed = match name {
            "settings.json" => self.settings.ingest(content),
            "keymap.json" => self.keymap.ingest(content),
            _ => false,
        };
        if changed {
            self.apply_config(name == "settings.json", cx);
        }
    }

    pub(super) fn apply_config(&mut self, appearance_changed: bool, cx: &mut Context<Self>) {
        let installed = molf_keymap::install(cx, self.keymap.loaded());
        // Diagnostics describe the current files, not a growing history of
        // editor saves. State recovery and watch failures live separately.
        self.config_problems = self.settings.snapshot().problems.iter()
            .map(|p| format!("settings.json:{}:{}: {}", p.line, p.column, p.message)).collect();
        self.config_problems.extend(self.keymap.loaded().problems.iter().chain(installed.iter())
            .map(|p| format!("{}:{}:{}: {}", p.file, p.line, p.column, p.message)));
        for problem in &self.config_problems {
            eprintln!("{problem}");
        }
        if appearance_changed {
            i18n::select(&self.settings.settings().appearance.language);
            themes::apply(&self.settings.settings().appearance, cx.window_appearance(), cx);
        }
        self.settings_changed(cx);
    }
}
