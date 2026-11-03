//! The session list beside the layout (S1–S3, W10): one list for every
//! window, in the person's order (D210). The window shows it and sends
//! gestures as calls; the order and the names change only by a person or a
//! reliable event of an agent.
//!
//! One list for every host (D211), as with one. A session of another host carries its name under its own; this
//! machine's carry none. What keeps a host from being served is one line
//! at the foot of the list, only while it does: a word, and a click for what
//! to do about it — infrastructure stays out of sight while all is well.

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, Theme, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogButtonProps,
    input::{InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, DragMoveEvent, Entity, FocusHandle, Focusable, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use molf_core::attention::Mark;
use molf_keymap::actions::sessions::*;
use molf_proto::SessionInfo;

use super::{
    host::status::{Action, Status},
    shell::{self, Dragged, Shell},
    table::{HostId, Key},
};
use crate::gui::scale::rems_from_px;
use crate::t;

mod row;

use row::Row;

/// The session's mark as a dot (S8, `molf_core::attention::mark`), on the
/// row and on the tab alike; nothing with neither an agent nor a program's
/// notice. Colour is never the only signal: waiting — or a program asking —
/// is a thick ring, a finished turn not yet seen a filled dot — of the
/// danger colour when it ended in an error (D299) — working a filled dot of
/// the accent, anything else a thin ring.
pub fn agent_dot(info: &SessionInfo, theme: &gpui_kit::component::Theme) -> Option<gpui_kit::Div> {
    let (color, hollow, thick) = match molf_core::attention::mark(info)? {
        Mark::Waiting => (theme.warning, true, true),
        Mark::Done => (theme.success, false, false),
        Mark::Failed => (theme.danger, false, false),
        Mark::Working => (theme.primary, false, false),
        Mark::Rest => (theme.muted_foreground, true, false),
    };
    Some(
        div()
            .size(rems_from_px(8.))
            .rounded_full()
            .flex_none()
            .when(hollow && thick, |d| d.border_2().border_color(color))
            .when(hollow && !thick, |d| d.border_1().border_color(color))
            .when(!hollow, |d| d.bg(color)),
    )
}

struct Editing {
    session: Key,
    input: Entity<InputState>,
    _subscription: Subscription,
}

pub struct SessionList {
    window: molf_layout::WindowId,
    focus: FocusHandle,
    /// The keyboard's row (S2).
    cursor: Option<Key>,
    editing: Option<Editing>,
    /// The window this list is in: a tab dropped on the list goes to it.
    view: gpui_kit::WeakEntity<super::window::WindowView>,
    /// Where a row being moved would land: before this index of the list.
    drop_index: Option<usize>,
    /// The host whose foot line has its popover open.
    open_line: Option<HostId>,
    _subscription: Subscription,
}

impl SessionList {
    pub fn new(
        window: molf_layout::WindowId,
        view: gpui_kit::WeakEntity<super::window::WindowView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let shell = shell::shell(cx);
        Self {
            window,
            view,
            focus: cx.focus_handle(),
            cursor: None,
            editing: None,
            drop_index: None,
            open_line: None,
            _subscription: cx.observe(&shell, |_, _, cx| cx.notify()),
        }
    }

    /// Into the list: the cursor lands on this window's active session, else
    /// on the first row (S2).
    pub fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        if self.cursor.is_none_or(|c| shell.session(c).is_none()) {
            let active = shell.model().selected_session(self.window);
            self.cursor =
                active.filter(|s| shell.session(*s).is_some()).or_else(|| shell.sessions().first().map(|(k, _)| *k));
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// Through the rows as they are shown.
    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let shown: Vec<Key> = shell.sessions().into_iter().map(|(k, _)| k).collect();
        if shown.is_empty() {
            return;
        }
        let next = match self.cursor.and_then(|c| shown.iter().position(|k| *k == c)) {
            Some(i) => (i as isize + delta).clamp(0, shown.len() as isize - 1) as usize,
            None => 0,
        };
        self.cursor = Some(shown[next]);
        cx.notify();
    }

    /// Click or Enter (S2): raise the window where the session is open; a
    /// hidden one opens in the active group of this window.
    fn show(&mut self, session: Key, cx: &mut Context<Self>) {
        let here = self.window;
        shell::later(cx, move |shell, cx| shell.reveal(session, here, cx));
        // Shown to be used: the keyboard goes with it.
        self.keyboard_to_terminal(cx);
    }

    fn keyboard_to_terminal(&self, cx: &mut Context<Self>) {
        let here = self.window;
        shell::later(cx, move |shell, cx| shell.focus_terminal(here, cx));
    }

    fn start_rename(&mut self, session: Key, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = shell::shell(cx).read(cx).session(session).map(|s| s.name.clone()) else { return };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("session-name-placeholder")));
        input.update(cx, |state, cx| {
            state.set_value(name, window, cx);
            state.select_all(window, cx);
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.commit_rename(window, cx),
            InputEvent::Blur => this.cancel_rename(cx),
            _ => {}
        });
        self.cursor = Some(session);
        self.editing = Some(Editing { session, input: input.clone(), _subscription: subscription });
        // The field exists on the next frame; it gets the keyboard then.
        window.defer(cx, move |window, cx| {
            let handle = input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        cx.notify();
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else { return };
        let value = editing.input.read(cx).value().to_string();
        let session = editing.session;
        shell::later(cx, move |shell, cx| shell.rename(session, Some(value), cx));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            cx.notify();
        }
    }

    /// Stop (S2, D302): the daemon decides whether to ask.
    fn stop(&mut self, session: Key, window: &mut Window, cx: &mut Context<Self>) {
        let handle = window.window_handle();
        shell::later(cx, move |shell, cx| shell.stop(session, handle, cx));
    }

    /// A row let go over the list: to where the pointer last said, or to
    /// `fallback` when it said nothing. Anywhere: the order is this
    /// window's, whichever host the rows are of (D210).
    fn drop_row(&mut self, drag: &Dragged, fallback: usize, cx: &mut Context<Self>) {
        let Dragged::Session(session) = *drag else { return };
        let to = self.drop_index.take().unwrap_or(fallback);
        shell::shell(cx).update(cx, |shell, _| shell.take_drag());
        shell::later(cx, move |shell, cx| shell.move_row(session, to, cx));
        cx.notify();
    }

    /// Where a row goes when dropped on this: `target`, while the pointer
    /// is over it.
    fn track_drop(&mut self, event: &DragMoveEvent<Dragged>, target: usize, cx: &mut Context<Self>) {
        let Dragged::Session(_) = *event.drag(cx) else { return };
        if !event.bounds.contains(&event.event.position) {
            return;
        }
        if self.drop_index != Some(target) {
            self.drop_index = Some(target);
            cx.notify();
        }
    }

    fn with_cursor(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, Key, &mut Context<Self>)) {
        if let Some(session) = self.cursor {
            f(self, session, cx);
        }
    }

    // ── Drawing ─────────────────────────────────────────────────────────

    /// Every host's rows, in the person's order (D211).
    fn rows(&self, focused: bool, shell: &Shell, cx: &Context<Self>) -> Vec<AnyElement> {
        let sessions = shell.sessions();
        let count = sessions.len();
        sessions
            .iter()
            .enumerate()
            .map(|(i, (key, info))| {
                // Shown here, in another window, or nowhere: the layout's
                // knowledge; everything else is the daemon's.
                let place = shell.model().whereabouts(*key, self.window);
                self.row(Row { key: *key, index: i, last: i + 1 == count, info, place }, focused, shell, cx)
            })
            .collect()
    }

    /// The foot of the list: a line per host that cannot be served as
    /// it is (D211) — a word, and on a click what it is and what to do.
    /// A host that is merely away with its rows in the list has none:
    /// its rows say "offline".
    fn foot(&self, shell: &Shell, cx: &Context<Self>) -> Option<AnyElement> {
        let lines: Vec<AnyElement> = shell
            .hosts()
            .into_iter()
            .filter_map(|host| {
                let status = shell.status(host);
                status.foot.then(|| self.foot_line(host, status, shell, cx))
            })
            .collect();
        if lines.is_empty() {
            return None;
        }
        let theme: &Theme = cx.theme();
        Some(
            v_flex()
                .debug_selector(|| "list-foot".into())
                .flex_none()
                .p_1()
                .gap(rems_from_px(2.))
                .border_t_1()
                .border_color(theme.border)
                .children(lines)
                .into_any_element(),
        )
    }

    fn foot_line(&self, host: HostId, status: Status, shell: &Shell, cx: &Context<Self>) -> AnyElement {
        let theme: &Theme = cx.theme();
        let name = shell.host_name(host);
        let word: SharedString = status.word.clone().into();
        let warn = status.warns();
        let selector = format!("host-line-{host}");
        let spoken = t!("host-line", host = name.as_str(), state = word.as_ref());
        let line = Button::new(SharedString::from(selector.clone()))
            .accessibility_label(spoken)
            .debug_selector({
                let selector = selector.clone();
                move || selector.clone()
            })
            .ghost()
            .w_full()
            .h(rems_from_px(30.))
            .child(
                gpui_kit::component::h_flex()
                    .w_full()
                    .gap_2()
                    .text_sm()
                    .child(
                        gpui_kit::component::Icon::new(IconName::HardDrive).xsmall().text_color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_left()
                            .child(SharedString::from(name)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(if warn { theme.warning } else { theme.muted_foreground })
                            .child(word),
                    ),
            );
        // The copy's progress, a thin bar under the line.
        let bar =
            status.progress.map(|done| {
                div().mx_2().h(px(2.)).rounded_full().bg(theme.border).child(
                    div().h_full().rounded_full().bg(theme.primary).w(gpui_kit::relative(f32::from(done) / 100.)),
                )
            });
        let open = self.open_line == Some(host);
        let list = cx.entity().downgrade();
        let details = status;
        let popover = gpui_kit::component::popover::Popover::new(SharedString::from(format!("{selector}-popover")))
            .anchor(gpui_kit::Anchor::BottomLeft)
            .trigger(line)
            .trigger_style(gpui_kit::StyleRefinement::default().w_full())
            .open(open)
            .on_open_change({
                let list = list.clone();
                move |open, _, cx| {
                    let open = *open;
                    let _ = list.update(cx, |this, cx| {
                        this.open_line = open.then_some(host);
                        cx.notify();
                    });
                }
            })
            .content(move |_, _, cx| trouble_details(host, &details, list.clone(), cx));
        v_flex().child(popover).children(bar).into_any_element()
    }
}

impl Focusable for SessionList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SessionList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.contains_focused(window, cx);
        let (rows, foot) = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            (self.rows(focused, shell, cx), self.foot(shell, cx))
        };
        // While a name is being typed the list's keys are not the list's:
        // Enter commits the name and must not also show the session, Delete
        // deletes a character and must not stop it. The context says so.
        let editing = self.editing.is_some();
        v_flex()
            .id("session-list")
            .when(!editing, |list| list.key_context("SessionList"))
            // Escape in the name field: the field has nothing to do with it
            // and passes it up; here it means "never mind".
            .on_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, window, cx| {
                if this.editing.is_some() {
                    this.cancel_rename(cx);
                    window.focus(&this.focus, cx);
                }
            }))
            .track_focus(&self.focus)
            .size_full()
            .p_1()
            .gap_1()
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_cursor(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.move_cursor(-1, cx)))
            .on_action(cx.listener(|this, _: &Show, _, cx| this.with_cursor(cx, |this, s, cx| this.show(s, cx))))
            .on_action(cx.listener(|this, _: &Rename, window, cx| {
                if let Some(s) = this.cursor {
                    this.start_rename(s, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ResetName, _, cx| {
                this.with_cursor(cx, |_, s, cx| shell::later(cx, move |shell, cx| shell.rename(s, None, cx)))
            }))
            .on_action(cx.listener(|this, _: &OpenInNewWindow, _, cx| {
                this.with_cursor(cx, |_, s, cx| shell::later(cx, move |shell, cx| shell.open_in_new_window(s, cx)))
            }))
            .on_action(cx.listener(|this, _: &Stop, window, cx| {
                if let Some(s) = this.cursor {
                    this.stop(s, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &LeaveList, _, cx| {
                // Back to the terminal (S2).
                this.cancel_rename(cx);
                this.keyboard_to_terminal(cx);
            }))
            .child(v_flex().id("session-rows").flex_1().overflow_y_scroll().p_1().gap(rems_from_px(2.)).children(rows))
            .children(foot)
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Dragged>, _, cx| {
                if !event.bounds.contains(&event.event.position) && this.drop_index.take().is_some() {
                    cx.notify();
                }
            }))
            // A row let go anywhere over the list — a gap between rows, the
            // space below them — stays the list's: where the line last stood,
            // or nowhere. Otherwise the layout under the list took it and
            // split beside the list instead of moving the row. GPUI gives a
            // drop to the innermost taker only, so a row under the pointer
            // comes first. A tab is handed to the list's group as it
            // would have reached it: `can_drop` cannot let it through, since
            // GPUI takes the drag before it asks.
            .on_drop(cx.listener(|this, drag: &Dragged, window, cx| match (*drag, this.drop_index) {
                (Dragged::Session(_), Some(target)) => this.drop_row(drag, target, cx),
                (Dragged::Session(_), None) => {
                    shell::shell(cx).update(cx, |shell, _| shell.take_drag());
                }
                (Dragged::Tab(_), _) => {
                    // After this update: the window reads the list as it
                    // takes the drop.
                    let (drag, view) = (*drag, this.view.clone());
                    window.defer(cx, move |window, cx| {
                        let _ = view.update(cx, |view, cx| view.drop_on_list(&drag, window, cx));
                    });
                }
            }))
    }
}

/// What a foot line's popover says and offers: the host's status
/// whole, and a way to its page in the settings.
fn trouble_details(
    host: HostId,
    status: &Status,
    list: gpui_kit::WeakEntity<SessionList>,
    cx: &mut Context<gpui_kit::component::popover::PopoverState>,
) -> AnyElement {
    let theme: &Theme = cx.theme();
    let close = {
        let list = list.clone();
        move |cx: &mut App| {
            let _ = list.update(cx, |this, cx| {
                this.open_line = None;
                cx.notify();
            });
        }
    };
    let button = |id: String, label: String| {
        let id = format!("{id}-{host}");
        Button::new(SharedString::from(id.clone())).debug_selector(move || id.clone()).label(label).small()
    };
    let mut actions = Vec::new();
    match status.action {
        // A try again can need a look at how the host is reached first.
        // Pairing anew is the phone's; the window, never refused a
        // handshake, would only try again.
        Some(Action::Retry | Action::Pair) => {
            actions.push(button("host-settings".into(), t!("host-settings")).ghost().on_click({
                let close = close.clone();
                move |_, _, cx| {
                    close(cx);
                    crate::gui::settings::open_on(Some(crate::gui::settings::Section::Host), Some(host), cx);
                }
            }))
        }
        Some(Action::Start | Action::Bring | Action::Reopen) | None => {}
    }
    if let Some(action) = status.action {
        let id = match action {
            Action::Retry | Action::Pair => "host-retry",
            Action::Start => "host-start",
            Action::Bring => "host-bring",
            Action::Reopen => "host-reopen",
        };
        let close = close.clone();
        let button = button(id.into(), crate::gui::host::status::label(action)).on_click(move |_, _, cx| {
            close(cx);
            shell::later(cx, move |shell, cx| shell.act_on(host, action, cx));
        });
        actions.push(button.primary());
    }
    let copy = status.said.clone().map(|said| {
        Button::new(SharedString::from(format!("host-copy-{host}")))
            .label(t!("host-copy"))
            .small()
            .ghost()
            .on_click(move |_, _, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(said.clone())))
    });
    v_flex()
        .w(rems_from_px(280.))
        .gap_3()
        .child(
            v_flex()
                .gap_1()
                .child(div().text_sm().text_color(theme.foreground).child(SharedString::from(status.title.clone())))
                .children(status.detail.iter().map(|body| {
                    div().text_xs().text_color(theme.muted_foreground).child(SharedString::from(body.clone()))
                })),
        )
        .children(status.said.clone().map(|said| {
            div()
                .p_2()
                .rounded(theme.radius)
                .bg(theme.secondary)
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .child(SharedString::from(said))
        }))
        .when(!actions.is_empty() || copy.is_some(), |d| {
            d.child(gpui_kit::component::h_flex().gap_2().justify_end().children(copy).children(actions))
        })
        .into_any_element()
}

/// What the question before Shut down daemon says: the title by how many
/// programs run, the sentence by what comes back (`Shell::returns`) and
/// whether a program can be named — each case its own whole sentence.
pub(in crate::gui) fn shut_down_question(running: usize, program: &str, returns: shell::Returns) -> (String, String) {
    use shell::Returns;
    let title = t!("shut-down-confirm-title", running = running);
    let body = match (returns, program.is_empty()) {
        (Returns::Output, true) => t!("shut-down-confirm-body-unnamed"),
        (Returns::Output, false) => t!("shut-down-confirm-body", program = program),
        (Returns::Tabs, true) => t!("shut-down-confirm-body-tabs-unnamed"),
        (Returns::Tabs, false) => t!("shut-down-confirm-body-tabs", program = program),
        (Returns::Nothing, true) => t!("shut-down-confirm-body-gone-unnamed"),
        (Returns::Nothing, false) => t!("shut-down-confirm-body-gone", program = program),
    };
    (title, body)
}

/// The question before Shut down daemon while programs run (D302, D336):
/// how many, one of them by name, and what comes back afterwards — which
/// `sessions.restore` and `sessions.keep_output` decide, each case its own
/// sentence.
pub(in crate::gui) fn ask_shut_down((title, body): (String, String), window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .confirm()
            .title(SharedString::from(title.clone()))
            .description(SharedString::from(body.clone()))
            .button_props(
                DialogButtonProps::default()
                    .show_cancel(true)
                    .ok_text(t!("shut-down-confirm-ok"))
                    .cancel_text(t!("dialog-cancel")),
            )
            .on_ok(move |_, _, cx| {
                shell::later(cx, move |shell, cx| shell.shut_down_daemon_now(cx));
                true
            })
    });
}

/// The question before a Stop that would end `program` (S2, D302); "no"
/// leaves the session as it was, a yes ends the process that was asked
/// about, not one that replaced it meanwhile.
pub(in crate::gui) fn ask_stop(
    session: Key,
    incarnation: u32,
    name: &str,
    program: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let body = if program.is_empty() {
        t!("stop-confirm-body-unnamed", name = name)
    } else {
        t!("stop-confirm-body", name = name, program = program)
    };
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .confirm()
            .title(SharedString::from(t!("stop-confirm-title")))
            .description(SharedString::from(body.clone()))
            .button_props(
                DialogButtonProps::default()
                    .show_cancel(true)
                    .ok_text(t!("stop-confirm-ok"))
                    .cancel_text(t!("dialog-cancel")),
            )
            .on_ok(move |_, _, cx| {
                shell::later(cx, move |shell, cx| shell.stop_incarnation(session, incarnation, cx));
                true
            })
    });
}
