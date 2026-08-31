//! A window shaped like molf's future interface, marked up for accessibility.
//!
//! The question this spike answers is not "does AccessKit work" — Zed ships it
//! — but "can *our* window model be seen from outside": tabs, split panes, a
//! terminal and a status bar, named well enough that a driver can find a tab
//! and press a button without knowing pixel coordinates.
//!
//! It exposes two channels on purpose, so the measurement can compare them:
//!
//!   * the platform one — the AT-SPI tree that AccessKit publishes over D-Bus,
//!     which any outside tool can read;
//!   * the in-process one — `Window::debug_a11y_tree_json`, dumped to a file,
//!     which costs one call instead of one D-Bus round trip per property.
//!
//! Environment:
//!   MOLF_A11Y_DUMP=<path>   write the in-process tree dump there, every second
//!   MOLF_DEMO_LINES=<n>     scrollback lines per terminal (default 6)
//!   MOLF_DEMO_FONT=<name>   font family (default "DejaVu Sans")
//!   MOLF_DEMO_NO_A11Y_ACTION=1  drop the explicit Click handler on the button,
//!                           to find out whether `on_click` alone is enough
//!   MOLF_DEMO_ANIMATE=1     redraw continuously, to measure frame cost
//!   MOLF_DEMO_QUIT_MS=<ms>  quit after N milliseconds and print frame stats

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AccessibleAction, App, Bounds, Context, FocusHandle, Role, SharedString, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, rgb, size, text,
};
use gpui_platform::application;

/// Frame intervals, kept so the demo can report what an animation actually
/// cost. A screenshot cannot answer "does it stutter"; these numbers can.
#[derive(Default)]
struct Frames {
    last: Option<Instant>,
    intervals: Vec<Duration>,
}

impl Frames {
    fn record(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last {
            self.intervals.push(now - last);
        }
        self.last = Some(now);
    }

    fn report(&self) -> String {
        if self.intervals.is_empty() {
            return "no frames".into();
        }
        let mut sorted: Vec<f64> =
            self.intervals.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let at = |p: usize| sorted[(sorted.len() - 1) * p / 100];
        format!(
            "frames {} · p50 {:.2} ms · p90 {:.2} ms · p99 {:.2} ms · max {:.2} ms",
            sorted.len(),
            at(50),
            at(90),
            at(99),
            sorted[sorted.len() - 1]
        )
    }
}

struct Workbench {
    focus_handle: FocusHandle,
    tabs: Vec<SharedString>,
    active_tab: usize,
    panes: usize,
    lines: Vec<SharedString>,
    frames: Rc<RefCell<Frames>>,
}

impl Workbench {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let this = Self {
            focus_handle,
            tabs: vec!["agent".into(), "build".into(), "shell".into()],
            active_tab: 0,
            panes: 1,
            lines: (1..=std::env::var("MOLF_DEMO_LINES")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(6))
                .map(|n| SharedString::from(format!("$ line {n} of scrollback")))
                .collect(),
            frames: Rc::new(RefCell::new(Frames::default())),
        };

        // A steady redraw is the only way to measure what a frame costs while
        // assistive technology is attached: without it the window draws once
        // and every later number is about an idle process.
        if std::env::var("MOLF_DEMO_ANIMATE").is_ok() {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(8)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }

        this
    }

    fn frames(&self) -> Rc<RefCell<Frames>> {
        self.frames.clone()
    }

    fn tab(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = index == self.active_tab;
        let label = self.tabs[index].clone();
        div()
            .id(("tab", index))
            .focusable()
            .tab_stop(true)
            .role(Role::Tab)
            .aria_label(label.clone())
            .debug_selector({
                let label = label.clone();
                move || format!("tab:{label}")
            })
            .aria_selected(selected)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(self.tabs.len())
            .px_3()
            .py_1()
            .when(selected, |el| el.bg(rgb(0x313244)))
            .when(!selected, |el| el.bg(rgb(0x1e1e2e)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.active_tab = index;
                cx.notify();
            }))
            // The same effect, reachable without a pointer: this is what a
            // driver calls instead of clicking at coordinates.
            .on_a11y_action(AccessibleAction::Click, {
                let this = cx.entity().downgrade();
                move |_, _, cx| {
                    this.update(cx, |this: &mut Self, cx| {
                        this.active_tab = index;
                        cx.notify();
                    })
                    .ok();
                }
            })
            .child(text!(label))
    }

    fn pane(&self, index: usize) -> impl IntoElement + use<> {
        div()
            .id(("pane", index))
            .role(Role::Pane)
            .aria_label(SharedString::from(format!("Pane {}", index + 1)))
            .flex_1()
            .flex()
            .flex_col()
            .bg(rgb(0x11111b))
            .p_2()
            .child(
                div()
                    .id(("terminal", index))
                    .role(Role::Terminal)
                    .aria_label(SharedString::from(format!("Terminal in pane {}", index + 1)))
                    .flex()
                    .flex_col()
                    .children(self.lines.iter().enumerate().map(|(line, content)| {
                        div()
                            .id(("line", index * 100 + line))
                            .role(Role::Label)
                            .aria_label(content.clone())
                            .text_sm()
                            .child(text!(content.clone()))
                    })),
            )
    }
}

impl Render for Workbench {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frames.borrow_mut().record();

        // Is an explicit accessible action needed at all, or does `on_click`
        // already answer a Click coming from outside? The flag exists so the
        // question is settled by measurement instead of by reading.
        let explicit_action = std::env::var("MOLF_DEMO_NO_A11Y_ACTION").is_err();
        let entity = cx.entity().downgrade();

        // Built eagerly: a lazy `map` would hold the borrow of `cx` until the
        // element tree is assembled, and the tree needs `cx` itself.
        let mut tabs = Vec::new();
        for index in 0..self.tabs.len() {
            tabs.push(self.tab(index, cx));
        }
        let mut panes = Vec::new();
        for index in 0..self.panes {
            panes.push(self.pane(index));
        }

        div()
            .id("workbench")
            .role(Role::Application)
            .aria_label("molf")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            // GPUI's default family is not installed here, and a missing family
            // costs ~80 ms per frame — measured in `plugin-contract`. Without
            // this line every frame number below would be about the font.
            .font_family(SharedString::from(
                std::env::var("MOLF_DEMO_FONT").unwrap_or_else(|_| "DejaVu Sans".into()),
            ))
            .bg(rgb(0x1e1e2e))
            .text_color(rgb(0xcdd6f4))
            .child(
                div()
                    .id("toolbar")
                    .role(Role::Toolbar)
                    .aria_label("Workspace toolbar")
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .child(
                        div()
                            .id("split")
                            .focusable()
                            .tab_stop(true)
                            .role(Role::Button)
                            .aria_label("Split pane")
                            .debug_selector(|| "split".into())
                            .px_3()
                            .py_1()
                            .bg(rgb(0x89b4fa))
                            .text_color(rgb(0x1e1e2e))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.panes = (this.panes + 1).min(4);
                                cx.notify();
                            }))
                            .when(explicit_action, |el| {
                                el.on_a11y_action(AccessibleAction::Click, {
                                    let this = entity.clone();
                                    move |_, _, cx| {
                                        this.update(cx, |this: &mut Self, cx| {
                                            this.panes = (this.panes + 1).min(4);
                                            cx.notify();
                                        })
                                        .ok();
                                    }
                                })
                            })
                            .child(text!("Split pane")),
                    )
                    // A control with no click handler at all: it exists to
                    // answer whether a role alone is enough to be pressable
                    // from outside, or whether the handler is what creates the
                    // action.
                    .child(
                        div()
                            .id("close")
                            .focusable()
                            .tab_stop(true)
                            .role(Role::Button)
                            .aria_label("Close tab")
                            .px_3()
                            .py_1()
                            .bg(rgb(0x45475a))
                            .child(text!("Close tab")),
                    )
                    .child(
                        div()
                            .id("tabs")
                            .role(Role::TabList)
                            .aria_label("Open tabs")
                            .flex()
                            .gap_1()
                            .children(tabs),
                    ),
            )
            .child(
                div()
                    .id("splitter")
                    .role(Role::Splitter)
                    .aria_label("Pane layout")
                    .flex_1()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .p_2()
                    .children(panes),
            )
            .child(
                div()
                    .id("status")
                    .role(Role::Status)
                    .aria_label(SharedString::from(format!(
                        "{} panes, tab {}",
                        self.panes, self.tabs[self.active_tab]
                    )))
                    .px_2()
                    .py_1()
                    .bg(rgb(0x181825))
                    .text_sm()
                    .child(text!(format!(
                        "{} panes · {}",
                        self.panes, self.tabs[self.active_tab]
                    ))),
            )
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(900.), px(600.)), cx);
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| Workbench::new(window, cx)),
            )
            .expect("window");

        let frames = window
            .update(cx, |workbench, _, _| workbench.frames())
            .expect("frames");

        let dump_path = std::env::var("MOLF_A11Y_DUMP").ok();
        let quit_after: Option<u64> =
            std::env::var("MOLF_DEMO_QUIT_MS").ok().and_then(|v| v.parse().ok());

        cx.spawn(async move |cx| {
            let started = Instant::now();
            let mut announced = false;
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;

                // The tree only exists while assistive technology is attached:
                // GPUI builds it in `end_frame` and only when `a11y.is_active()`.
                // So `None` here is a fact about the *client*, not about us.
                let dumped = Instant::now();
                let dump = cx
                    .update_window(window.into(), |_, window, _| window.debug_a11y_tree_json())
                    .ok()
                    .flatten();
                let dump_took = dumped.elapsed();

                if let Some(json) = dump {
                    if !announced {
                        println!(
                            "a11y: tree is live, {} bytes, in-process dump took {:.2} ms",
                            json.len(),
                            dump_took.as_secs_f64() * 1000.0
                        );
                        announced = true;
                    }
                    if let Some(path) = &dump_path {
                        let _ = std::fs::write(path, &json);
                    }
                } else if !announced {
                    println!("a11y: no tree yet (no assistive technology attached)");
                }

                if let Some(ms) = quit_after {
                    if started.elapsed() >= Duration::from_millis(ms) {
                        println!("{}", frames.borrow().report());
                        let _ = cx.update(|cx| cx.quit());
                        break;
                    }
                }
            }
        })
        .detach();
    });
}

/// The layer without a window: the same application, but there is no platform —
/// GPUI fakes it whole. These run in CI, finish in milliseconds and depend on
/// neither a compositor nor an accessibility bus.
///
/// Note what the elements are found by: a debug selector, not the label the
/// outside world sees. GPUI's test platform leaves accessibility switched off,
/// so the same button is `"split"` here and `"Split pane"` outside.
#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    fn open(cx: &mut TestAppContext) -> (gpui::WindowHandle<Workbench>, VisualTestContext) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |window, cx| {
                cx.new(|cx| Workbench::new(window, cx))
            })
            .unwrap()
        });
        let visual = VisualTestContext::from_window(window.into(), cx);
        (window, visual)
    }

    #[gpui::test]
    fn clicking_split_adds_a_pane(cx: &mut TestAppContext) {
        let (window, mut cx) = open(cx);
        let workbench = window.root(&mut cx).unwrap();

        assert_eq!(workbench.read_with(&cx, |w, _| w.panes), 1);

        let button = cx.debug_bounds("split").expect("the button was painted");
        cx.simulate_click(button.center(), Modifiers::none());

        assert_eq!(workbench.read_with(&cx, |w, _| w.panes), 2, "the pane was not added");
    }

    #[gpui::test]
    fn clicking_a_tab_selects_it(cx: &mut TestAppContext) {
        let (window, mut cx) = open(cx);
        let workbench = window.root(&mut cx).unwrap();

        let tab = cx.debug_bounds("tab:build").expect("the tab was painted");
        cx.simulate_click(tab.center(), Modifiers::none());

        let (active, label) = workbench.read_with(&cx, |w, _| {
            (w.active_tab, w.tabs[w.active_tab].to_string())
        });
        assert_eq!((active, label.as_str()), (1, "build"));
    }

    #[gpui::test]
    fn panes_are_capped_at_four(cx: &mut TestAppContext) {
        let (window, mut cx) = open(cx);
        let workbench = window.root(&mut cx).unwrap();

        for _ in 0..10 {
            let button = cx.debug_bounds("split").expect("the button was painted");
            cx.simulate_click(button.center(), Modifiers::none());
        }

        assert_eq!(workbench.read_with(&cx, |w, _| w.panes), 4, "the cap did not hold");
    }
}
