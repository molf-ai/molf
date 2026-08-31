//! The status bar.
//!
//! It updates **on events**, not every frame. In the previous version it
//! displayed the frame rate — that is, every frame created a reason to draw
//! the next one. A metric that generates work just to display itself breaks
//! the quiet at idle; there is no such metric here.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Context, Entity, MouseButton, SharedString, Subscription, Window, div, px};

use crate::ui::{Icon, Tone};
use crate::plugin::{Event};
use crate::plugin::Health;

use crate::icons::glyph;
use crate::plugin_model::{PluginModel, PluginNotice};
use crate::theme::Theme;

/// A tooltip: GPUI asks for a view, not for a string.
pub struct TextTooltip(pub String);

impl Render for TextTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(6.))
            .py(px(3.))
            .bg(gpui::rgb(0x22222f))
            .border_1()
            .border_color(gpui::rgb(0x2e2e3d))
            .rounded(px(4.))
            .text_size(px(11.))
            .text_color(gpui::rgb(0xd6dbe8))
            .child(SharedString::from(self.0.clone()))
    }
}

struct Toast {
    text: String,
    tone: Tone,
    at: Instant,
}

pub struct StatusBar {
    model: Entity<PluginModel>,
    theme: Arc<Theme>,
    toasts: Vec<Toast>,
    pub renders: u64,
    /// A built-in clock: an interface element with no relation to the plugin
    /// whatsoever. It is needed as a control group — if it updates as jerkily
    /// as the plugin's panel, then the problem is not with plugins but with
    /// how the window receives background updates at all.
    ticks: u64,
    last_tick: Option<std::time::Duration>,
    _clock: Option<gpui::Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl StatusBar {
    pub fn new(model: Entity<PluginModel>, theme: Arc<Theme>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&model, |_, _, cx| cx.notify());
        let subscribe = cx.subscribe(&model, |this, _, notice, cx| {
            if let PluginNotice::Toast { text, tone } = notice {
                this.toasts.push(Toast {
                    text: text.clone(),
                    tone: *tone,
                    at: Instant::now(),
                });
                cx.notify();
            }
        });
        // The clock ticks once a second from a background task — in exactly
        // the same way a snapshot arrives from a plugin: the background woke
        // it, the window applied it and marked itself dirty.
        let clock = cx.spawn(async move |this, cx| {
            loop {
                let started = Instant::now();
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let elapsed = started.elapsed();
                if this
                    .update(cx, |bar: &mut StatusBar, cx| {
                        bar.ticks += 1;
                        bar.last_tick = Some(elapsed);
                        if elapsed > Duration::from_millis(1100) {
                            println!(
                                "встроенные часы: тик на 1000 мс пришёл через {:.0} мс",
                                elapsed.as_secs_f64() * 1000.0
                            );
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });

        Self {
            model,
            theme,
            toasts: Vec::new(),
            renders: 0,
            ticks: 0,
            last_tick: None,
            _clock: Some(clock),
            _subscriptions: vec![observe, subscribe],
        }
    }
}

impl Render for StatusBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let t = self.theme.clone();
        let model = self.model.read(cx);
        let hover = t.hover;

        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .h(px(22.))
            .px(px(10.))
            .bg(t.surface_sunken)
            .border_t_1()
            .border_color(t.border)
            .text_size(px(11.))
            .text_color(t.muted);

        if let Some(item) = model.status().cloned() {
            let action = item.action.clone();
            bar = bar.child(
                div()
                    .id("status-plugin")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.))
                    .px(px(6.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .text_color(t.tone(item.tone))
                    .when_some(item.icon, |d, icon| d.child(glyph(icon)))
                    .child(SharedString::from(item.text.clone()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(id) = action.clone() {
                                this.model.update(cx, |model, _| {
                                    model.emit(Event::Action(crate::plugin::ActionEvent { id, inputs: vec![] }));
                                });
                            }
                        }),
                    ),
            );
        }

        // The plugin's health is shown only when it is not "fine": "all is
        // well" is the absence of messages, not one more caption.
        let health = model.health().clone();
        if !matches!(health, Health::Ok) {
            let (text, tone) = match &health {
                Health::Unresponsive => ("плагин не отвечает".to_string(), Tone::Warning),
                Health::Restarted { count, .. } => {
                    (format!("плагин перезапущен ({count})"), Tone::Warning)
                }
                Health::GaveUp { .. } => ("плагин отключён".to_string(), Tone::Danger),
                Health::Misbehaved { .. } => ("плагин нарушил контракт".to_string(), Tone::Danger),
                Health::Ok => unreachable!(),
            };
            bar = bar.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(4.))
                    .items_center()
                    .text_color(t.tone(tone))
                    .child(glyph(Icon::Warning))
                    .child(SharedString::from(text)),
            );
        }

        bar = bar.child(div().flex_grow_1());

        self.toasts.retain(|toast| toast.at.elapsed() < std::time::Duration::from_secs(4));
        for toast in self.toasts.iter().rev().take(1) {
            bar = bar.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(4.))
                    .items_center()
                    .text_color(t.tone(toast.tone))
                    .child(glyph(match toast.tone {
                        Tone::Danger | Tone::Warning => Icon::Warning,
                        _ => Icon::Check,
                    }))
                    .child(SharedString::from(toast.text.clone())),
            );
        }

        // The control group: a clock with no relation to the plugin.
        bar = bar.child(div().text_color(t.muted).child(SharedString::from(format!(
            "часы {} · тик {:.0} мс",
            self.ticks,
            self.last_tick.map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
        ))));

        // The last completed round trip is the only metric on show. It
        // changes on events rather than per frame, and therefore generates no
        // frames.
        if let Some(trip) = model.metrics().last() {
            bar = bar.child(div().text_color(t.muted).child(SharedString::from(format!(
                "{} · отклик {:.1} мс",
                model.runtime(),
                trip.total.as_secs_f64() * 1000.0
            ))));
        }

        bar
    }
}
