//! The terminal in the middle of the window.
//!
//! The content is a stub, **the boundary is real**: this is a separate entity
//! that is not redrawn at all when the panel updates. When a real engine
//! arrives, only the insides will be replaced.

use gpui::prelude::*;
use gpui::{Context, SharedString, Window, div, px};

use std::sync::Arc;

use crate::theme::Theme;

pub struct TerminalView {
    theme: Arc<Theme>,
    title: String,
    lines: Vec<(String, Line)>,
    pub renders: u64,
}

pub enum Line {
    Prompt,
    Output,
    Dim,
}

impl TerminalView {
    pub fn new(theme: Arc<Theme>, cwd: &str) -> Self {
        let short = cwd.rsplit('/').next().unwrap_or(cwd).to_string();
        Self {
            theme,
            title: format!("zsh — {short}"),
            lines: vec![
                ("$ claude".into(), Line::Prompt),
                ("Работаю над панелью Source Control.".into(), Line::Output),
                ("Плагин собран в wasm и подключён; жду событий.".into(), Line::Output),
                (String::new(), Line::Dim),
                ("$ git status --short".into(), Line::Prompt),
                ("то же самое слева — панелью, а не текстом".into(), Line::Dim),
                ("$ ▌".into(), Line::Prompt),
            ],
            renders: 0,
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let t = &self.theme;

        let tab = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .px(px(12.))
            .bg(t.surface)
            .border_b_1()
            .border_color(t.border)
            .text_size(px(12.))
            .text_color(t.foreground)
            .child("▤")
            .child(SharedString::from(self.title.clone()));

        let mut screen = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(14.))
            .flex_grow_1()
            .bg(t.background)
            .font_family(t.mono_font.clone())
            .text_size(px(12.5));

        for (text, kind) in &self.lines {
            let color = match kind {
                Line::Prompt => t.accent,
                Line::Output => t.foreground,
                Line::Dim => t.muted,
            };
            screen = screen.child(div().text_color(color).child(SharedString::from(text.clone())));
        }

        div().flex().flex_col().size_full().child(tab).child(screen)
    }
}
