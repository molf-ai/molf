//! The window: the layout and the side strip.
//!
//! The shell holds four areas and **does not observe the plugin model**: its
//! business is who stands where and which panel is open. A snapshot update is
//! none of its concern, and therefore does not redraw it.
//!
//! Three of the four areas are embedded as cached: a view marked cached
//! reuses its previous result wholesale when drawing, as long as its entity is
//! not marked dirty. Hence the precision: a snapshot arrives, the panel is
//! redrawn, and the terminal and the status bar are left untouched.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{Context, Entity, MouseButton, SharedString, StyleRefinement, Window, div, px};


use crate::icons::glyph;
use crate::panel::PanelView;
use crate::plugin_model::PluginModel;
use crate::status_bar::{StatusBar, TextTooltip};
use crate::terminal_view::TerminalView;
use crate::theme::Theme;

/// A panel a plugin puts in the side strip. In the first experiment this came
/// from the manifest; here there is no manifest yet, so the host is told about
/// the one panel it has.
#[derive(Clone)]
pub struct ViewSlot {
    pub plugin: String,
    pub view: String,
    pub title: String,
    pub icon: crate::ui::Icon,
}

pub struct Shell {
    pub views: Vec<ViewSlot>,
    pub theme: Arc<Theme>,
    /// Kept alive here on purpose: the model owns the delivery task, and
    /// dropping the last reference would silently stop snapshots arriving.
    #[allow(dead_code)]
    pub model: Entity<PluginModel>,
    pub panel: Entity<PanelView>,
    pub terminal: Entity<TerminalView>,
    pub status: Entity<StatusBar>,
    /// Which panel is open: the plugin and the contribution. `None` means
    /// only the terminal is visible.
    active: Option<(String, String)>,
    pub renders: u64,
}

impl Shell {
    pub fn new(
        views: Vec<ViewSlot>,
        theme: Arc<Theme>,
        model: Entity<PluginModel>,
        panel: Entity<PanelView>,
        terminal: Entity<TerminalView>,
        status: Entity<StatusBar>,
    ) -> Self {
        let active = views.first().map(|v| (v.plugin.clone(), v.view.clone()));
        Self { views, theme, model, panel, terminal, status, active, renders: 0 }
    }

    fn activity_bar(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = self.theme.clone();
        let hover = t.hover;
        let mut bar = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .w(px(44.))
            .h_full()
            .pt(px(8.))
            .bg(t.surface_sunken)
            .border_r_1()
            .border_color(t.border);

        // The built-in terminal icon comes first and is built exactly like a
        // plugin's icon: both are entries in the contribution registry.
        let terminal_active = self.active.is_none();
        bar = bar.child(
            div()
                .id("view-terminal")
                .w(px(32.))
                .h(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .text_size(px(15.))
                .text_color(if terminal_active { t.foreground } else { t.muted })
                .bg(if terminal_active { t.surface_raised } else { gpui::transparent_black() })
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child("▤")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.active = None;
                        cx.notify();
                    }),
                ),
        );

        let views: Vec<_> = self
            .views
            .iter()
            .map(|v| (v.plugin.clone(), v.view.clone(), v.title.clone(), v.icon))
            .collect();

        for (plugin, view, title, icon) in views {
            let is_active =
                self.active.as_ref().map(|(p, v)| p == &plugin && v == &view).unwrap_or(false);
            let key = (plugin.clone(), view.clone());
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("view-{plugin}-{view}")))
                    .w(px(32.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .text_size(px(15.))
                    .text_color(if is_active { t.foreground } else { t.muted })
                    .bg(if is_active { t.surface_raised } else { gpui::transparent_black() })
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(glyph(icon))
                    .tooltip({
                        let title = title.clone();
                        move |_, cx| cx.new(|_| TextTooltip(title.clone())).into()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.active = Some(key.clone());
                            cx.notify();
                        }),
                    ),
            );
        }
        bar.into_any_element()
    }

    fn panel_header(&self) -> gpui::AnyElement {
        let t = self.theme.clone();
        let title = self
            .active
            .as_ref()
            .and_then(|(plugin, view)| {
                self.views
                    .iter()
                    .find(|v| &v.plugin == plugin && &v.view == view)
                    .map(|v| v.title.clone())
            })
            .unwrap_or_default();

        div()
            .flex()
            .flex_row()
            .items_center()
            .px(px(10.))
            .h(px(28.))
            .border_b_1()
            .border_color(t.border)
            .text_size(px(11.))
            .font_weight(gpui::FontWeight::BOLD)
            .text_color(t.muted)
            .child(SharedString::from(title.to_uppercase()))
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let t = self.theme.clone();
        let show_panel = self.active.is_some();
        let header = self.panel_header();
        let activity = self.activity_bar(cx);

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.background)
            .text_color(t.foreground)
            .font_family(t.ui_font.clone())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_grow_1()
                    .min_h_0()
                    .child(activity)
                    .when(show_panel, |row| {
                        row.child(
                            div()
                                .flex()
                                .flex_col()
                                .w(px(320.))
                                .h_full()
                                .border_r_1()
                                .border_color(t.border)
                                .child(header)
                                .child(self.panel.clone().cached(
                                    StyleRefinement::default().w(px(320.)).flex_grow(1.0),
                                )),
                        )
                    })
                    .child(
                        self.terminal
                            .clone()
                            .cached(StyleRefinement::default().flex_grow(1.0).h_full()),
                    ),
            )
            .child(self.status.clone().cached(StyleRefinement::default().w_full().h(px(22.))))
    }
}
