//! A tab with something alive in it, in place of a terminal (as in
//! `research/window-drag` of the archive): a counter driven by a timer. If a
//! move resets it, the view was rebuilt instead of carried (W3).

use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, FocusHandle, Focusable, Task, Window, div, prelude::*, rgb};
use molf_layout::SessionId;

pub struct Stub {
    pub session: SessionId,
    pub ticks: u64,
    focus: FocusHandle,
    _heartbeat: Task<()>,
}

impl Stub {
    pub fn spawn(session: SessionId, ticking: bool, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            // Tests run without the timer: the test scheduler counts a task
            // that never parks as a hang.
            let heartbeat = if ticking {
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_millis(100)).await;
                        if this.update(cx, |stub: &mut Stub, cx| {
                            stub.ticks += 1;
                            cx.notify();
                        })
                        .is_err()
                        {
                            break;
                        }
                    }
                })
            } else {
                Task::ready(())
            };
            Self { session, ticks: 0, focus: cx.focus_handle(), _heartbeat: heartbeat }
        })
    }
}

impl Focusable for Stub {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Stub {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        div()
            .id(("stub", self.session.0))
            .track_focus(&self.focus)
            .key_context("Terminal")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(if focused { rgb(0xe6e6e6) } else { rgb(0x8a8f98) })
            .child(format!("session {} · ticks {}", self.session.0, self.ticks))
    }
}
