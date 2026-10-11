//! The session list beside the layout (S1–S3, W10): one list for every
//! window, in the person's order (D210). The window shows it and sends
//! gestures as calls; the order and the names change only by a person or a
//! reliable event of an agent.
//!
//! One list for every computer (D211): Pinned, then Sessions, as with one.
//! A session of another computer carries its name under its own; this
//! machine's carry none. What keeps a computer from being served is one line
//! at the foot of the list, only while it does: a word, and a click for what
//! to do about it — infrastructure stays out of sight while all is well.

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, Theme, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{DialogButtonProps, DialogFooter},
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, PopupMenuItem},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, DragMoveEvent, Entity, FocusHandle, Focusable, Role, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use molf_keymap::actions::sessions::*;
use molf_layout::Whereabouts;
use molf_proto::{AgentState, SessionInfo};

use super::{
    computer::line::LinkState,
    computer::link::{Failure, Refusal},
    control::control_with_id,
    shell::{self, Dragged, Shell},
    table::{Computer, HERE, Key},
};
use crate::gui::scale::rems_from_px;
use crate::t;

struct RowGhost(SharedString);

impl Render for RowGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px_2()
            .py_1()
            .rounded(rems_from_px(4.))
            .bg(theme.secondary)
            .border_1()
            .border_color(theme.border)
            .text_sm()
            .child(self.0.clone())
    }
}

/// The agent's state as a dot (S8), on the row and on the tab alike; nothing
/// when there is no agent. Colour is never the only signal: waiting is a
/// thick ring, a finished turn not yet seen a filled dot, working a filled
/// dot of the accent, anything else a thin ring.
pub fn agent_dot(info: &SessionInfo, theme: &gpui_kit::component::Theme) -> Option<gpui_kit::Div> {
    let agent = info.agent.as_ref()?;
    let (color, hollow, thick) = match (agent.state, agent.seen) {
        (AgentState::Waiting, _) => (theme.warning, true, true),
        (AgentState::Done, false) => (theme.success, false, false),
        (AgentState::Working, _) => (theme.primary, false, false),
        (AgentState::Done, true) | (AgentState::Present, _) | (AgentState::Unknown, _) => {
            (theme.muted_foreground, true, false)
        }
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

/// Closing the tab of an unpinned session with a program running (D115):
/// pin it and hide the tab, stop it, or leave everything as it was. The
/// process asked about is the one stopped: a shell replaced meanwhile is
/// not.
pub fn confirm_close(session: Key, incarnation: u32, name: String, program: String, window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let button = |id: &'static str, button: Button| div().debug_selector(move || id.into()).child(button);
        alert
            .title(SharedString::from(t!("close-confirm-title", name = name.as_str())))
            .description(SharedString::from(t!("close-confirm-body", program = program.as_str())))
            .footer(
                DialogFooter::new()
                    .child(button(
                        "close-cancel",
                        Button::new("close-cancel")
                            .label(t!("dialog-cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ))
                    .child(button(
                        "close-stop",
                        Button::new("close-stop").label(t!("close-confirm-stop")).danger().on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                shell::later(cx, move |shell, cx| shell.stop_incarnation(session, incarnation, cx));
                            },
                        ),
                    ))
                    .child(button(
                        "close-pin",
                        Button::new("close-pin").label(t!("close-confirm-pin")).primary().on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                shell::later(cx, move |shell, cx| shell.pin_and_hide(session, cx));
                            },
                        ),
                    )),
            )
    });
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
    /// Where a row being moved would land: before this index of the list,
    /// in the part that is pinned or not (D115).
    drop_index: Option<Slot>,
    /// The computer whose foot line has its popover open.
    open_line: Option<Computer>,
    _subscription: Subscription,
}

/// A place in the list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Slot {
    index: usize,
    pinned: bool,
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

    /// Stop (S2): with a living agent, a question first; the answer "no"
    /// leaves the session as it was.
    fn stop(&mut self, session: Key, window: &mut Window, cx: &mut Context<Self>) {
        let shell = shell::shell(cx);
        let (alive, name) = {
            let shell = shell.read(cx);
            (shell.agent_alive(session), shell.session(session).map(|s| s.name.clone()).unwrap_or_default())
        };
        if !alive {
            shell::later(cx, move |shell, cx| shell.stop(session, cx));
            return;
        }
        window.open_alert_dialog(cx, move |alert, _, _| {
            alert
                .confirm()
                .title(SharedString::from(t!("stop-confirm-title")))
                .description(SharedString::from(t!("stop-confirm-body", name = name.as_str())))
                .button_props(
                    DialogButtonProps::default()
                        .show_cancel(true)
                        .ok_text(t!("stop-confirm-ok"))
                        .cancel_text(t!("dialog-cancel")),
                )
                .on_ok(move |_, _, cx| {
                    shell::later(cx, move |shell, cx| shell.stop(session, cx));
                    true
                })
        });
    }

    /// A row let go over the list: to where the pointer last said, or to
    /// `fallback` when it said nothing. Anywhere: the order is this
    /// window's, whichever computer the rows are of (D210).
    fn drop_row(&mut self, drag: &Dragged, fallback: Slot, cx: &mut Context<Self>) {
        let Dragged::Session(session) = *drag else { return };
        let Slot { index: to, pinned } = self.drop_index.take().unwrap_or(fallback);
        shell::shell(cx).update(cx, |shell, _| shell.take_drag());
        shell::later(cx, move |shell, cx| {
            // A session that ended while it was dragged has no place
            // to move from, and nothing to ask the daemon.
            let Some(from) = shell.position(session) else { return };
            // `to` counts the row being moved; the order's index is after
            // it is taken out.
            let index = if to > from { to - 1 } else { to };
            shell.reorder(session, index, pinned, cx);
        });
        cx.notify();
    }

    /// Where a row goes when dropped on this: `target`, while the pointer
    /// is over it.
    fn track_drop(&mut self, event: &DragMoveEvent<Dragged>, target: Slot, cx: &mut Context<Self>) {
        let Dragged::Session(_) = *event.drag(cx) else { return };
        if !event.bounds.contains(&event.event.position) {
            return;
        }
        if self.drop_index != Some(target) {
            self.drop_index = Some(target);
            cx.notify();
        }
    }

    /// The head of a section (D115): its name and how many rows it holds. A
    /// row dropped on it joins the section at the boundary — the end of the
    /// pinned rows, the start of the others.
    fn section_head(&self, pinned: bool, count: usize, boundary: usize, cx: &Context<Self>) -> AnyElement {
        let theme: &Theme = cx.theme();
        let target = Slot { index: boundary, pinned };
        let label = if pinned { t!("sessions-section-pinned") } else { t!("sessions-section-others") };
        div()
            .id(if pinned { "head-pinned" } else { "head-others" })
            .debug_selector(move || if pinned { "head-pinned".into() } else { "head-others".into() })
            .flex()
            .items_baseline()
            .gap_2()
            .h(rems_from_px(26.))
            .px_2()
            .mt_1()
            .rounded(theme.radius)
            .text_xs()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(theme.muted_foreground)
            .when(self.drop_index == Some(target), |s| s.bg(theme.drop_target))
            .child(SharedString::from(label))
            .child(div().font_weight(gpui_kit::FontWeight::NORMAL).child(SharedString::from(count.to_string())))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| this.track_drop(event, target, cx)),
            )
            .on_drop(cx.listener(move |this, drag: &Dragged, _, cx| this.drop_row(drag, target, cx)))
            .into_any_element()
    }

    /// Nothing pinned yet: where to drop a row to pin it.
    fn pinned_placeholder(&self, cx: &Context<Self>) -> AnyElement {
        let theme: &Theme = cx.theme();
        let target = Slot { index: 0, pinned: true };
        div()
            .id("pinned-empty")
            .debug_selector(|| "pinned-empty".into())
            .mx_1()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_dashed()
            .border_color(theme.border)
            .text_xs()
            .text_center()
            .text_color(theme.muted_foreground)
            .when(self.drop_index == Some(target), |s| s.bg(theme.drop_target))
            .child(SharedString::from(t!("sessions-pinned-empty")))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| this.track_drop(event, target, cx)),
            )
            .on_drop(cx.listener(move |this, drag: &Dragged, _, cx| this.drop_row(drag, target, cx)))
            .into_any_element()
    }

    fn with_cursor(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, Key, &mut Context<Self>)) {
        if let Some(session) = self.cursor {
            f(self, session, cx);
        }
    }

    // ── Drawing ─────────────────────────────────────────────────────────

    /// Two sections (D115), the pinned rows first, then the others, each
    /// under its head; the boundary is one index. Every computer's rows in
    /// them, in the person's order (D211).
    fn sections(&self, focused: bool, shell: &Shell, cx: &Context<Self>) -> Vec<AnyElement> {
        let sessions = shell.sessions();
        let pinned = shell.pinned_count();
        let mut rows = vec![self.section_head(true, pinned, pinned, cx)];
        if pinned == 0 {
            rows.push(self.pinned_placeholder(cx));
        }
        for (i, (key, info)) in sessions.iter().enumerate() {
            if i == pinned {
                rows.push(self.section_head(false, sessions.len() - pinned, pinned, cx));
            }
            let section_end = if info.pinned { pinned } else { sessions.len() };
            // Shown here, in another window, or nowhere: the layout's
            // knowledge; everything else is the daemon's.
            let place = shell.model().whereabouts(*key, self.window);
            rows.push(self.row(*key, i, section_end, info, place, focused, shell, cx));
        }
        if sessions.len() == pinned {
            rows.push(self.section_head(false, 0, pinned, cx));
        }
        rows
    }

    /// The foot of the list: a line per computer that cannot be served as
    /// it is (D211) — a word, and on a click what it is and what to do.
    /// A computer that is merely away with its rows in the list has none:
    /// its rows say "offline".
    fn foot(&self, shell: &Shell, cx: &Context<Self>) -> Option<AnyElement> {
        let lines: Vec<AnyElement> = shell
            .computers()
            .into_iter()
            .filter_map(|computer| {
                let trouble = Trouble::of(shell, computer)?;
                Some(self.foot_line(computer, trouble, shell, cx))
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

    fn foot_line(&self, computer: Computer, trouble: Trouble, shell: &Shell, cx: &Context<Self>) -> AnyElement {
        let theme: &Theme = cx.theme();
        let name = shell.computer_name(computer);
        let word: SharedString = trouble.word().into();
        let warn = matches!(trouble, Trouble::OtherBuild { .. } | Trouble::NeedsServer { .. } | Trouble::SignIn { .. });
        let selector = format!("computer-line-{computer}");
        let spoken = t!("computer-line", host = name.as_str(), state = word.as_ref());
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
            match trouble {
                Trouble::Installing { done, .. } => Some(div().mx_2().h(px(2.)).rounded_full().bg(theme.border).child(
                    div().h_full().rounded_full().bg(theme.primary).w(gpui_kit::relative(f32::from(done) / 100.)),
                )),
                _ => None,
            };
        let open = self.open_line == Some(computer);
        let list = cx.entity().downgrade();
        let details = trouble.clone();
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
                        this.open_line = open.then_some(computer);
                        cx.notify();
                    });
                }
            })
            .content(move |_, _, cx| trouble_details(computer, &details, list.clone(), cx));
        v_flex().child(popover).children(bar).into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        id: Key,
        index: usize,
        section_end: usize,
        info: &SessionInfo,
        place: Whereabouts,
        focused: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme: &Theme = cx.theme();
        let computer = id.computer;
        // A selector a test can name: this machine's sessions by their id as
        // ever, another computer's with its number before it.
        let tag = if computer == HERE { format!("{}", id.id) } else { format!("{computer}-{}", id.id) };
        // Open in no window: dimmed; in another: its number; the active tab
        // of this window: marked.
        let (hidden, other, active) = match place {
            Whereabouts::Hidden => (true, None, false),
            Whereabouts::Here { selected } => (false, None, selected),
            Whereabouts::Elsewhere { number } => (false, Some(number), false),
        };
        let at_cursor = focused && self.cursor == Some(id);
        let label: SharedString = info.name.clone().into();
        let cwd = info.cwd.display_from(shell.home_of(computer));
        // Away: the rows stay where they were, faded, and say so; the
        // terminal says it once more with what to do (D211).
        let away = !shell.connected_to(computer);
        // The folder is on the row itself; the tooltip adds the terminal's
        // title, and only when it says something else — a shell's title is
        // often its folder again.
        let tooltip: Option<SharedString> =
            (!info.title.is_empty() && info.title != cwd).then(|| info.title.clone().into());

        let dot = agent_dot(info, theme);
        // Where dictated text will go (V5), as on its tab: in the agent's
        // place for the few seconds it lasts.
        let dictating = shell
            .dictation()
            .filter(|dictation| dictation.target.session == id)
            .map(|dictation| super::voice::target_dot(dictation, cx));

        let name: AnyElement = match self.editing.as_ref().filter(|e| e.session == id) {
            Some(editing) => Input::new(&editing.input).xsmall().appearance(false).into_any_element(),
            None => div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(label.clone()).into_any_element(),
        };
        // Two lines: the name, and under it the folder (S1) — after the
        // computer's name, when it is another one (D211).
        let host = (computer != HERE).then(|| shell.computer_name(computer));
        let under: SharedString = if away { t!("session-offline").into() } else { cwd.clone().into() };
        let text = v_flex().flex_1().min_w_0().gap(px(1.)).child(name).child(
            gpui_kit::component::h_flex()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .overflow_hidden()
                .whitespace_nowrap()
                .children(
                    host.map(|host| div().flex_none().text_color(theme.foreground).child(SharedString::from(host))),
                )
                .child(div().min_w_0().overflow_hidden().text_ellipsis().child(under)),
        );

        // Where the session is when it is not here: another window, or none.
        let where_label: Option<SharedString> = match (other, hidden) {
            (Some(number), _) => Some(t!("session-in-window", n = number).into()),
            (None, true) => Some(t!("session-not-open").into()),
            _ => None,
        };
        // Pulled from the window that wants it (P16 in the archive): the
        // session in another window comes here, into the active group.
        let here = self.window;
        let bring = other.map(|_| {
            Button::new(SharedString::from(format!("bring-{tag}")))
                .icon(IconName::ArrowLeft)
                .ghost()
                .xsmall()
                .accessibility_label(t!("session-bring-here"))
                .invisible()
                .group_hover("row", |s| s.visible())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    shell::later(cx, move |shell, cx| shell.show_at(id, molf_layout::Place::Window(here), cx));
                    this.keyboard_to_terminal(cx);
                }))
        });
        let foreign = hidden || other.is_some();

        // A cross at the end of the row, on hover, as on a tab. It carries no
        // tooltip of its own: the row's tooltip is already showing there, and
        // two at once cover each other.
        let stop = Button::new(SharedString::from(format!("stop-{tag}")))
            .icon(IconName::Close)
            .ghost()
            .xsmall()
            .accessibility_label(t!("session-stop"))
            .invisible()
            .group_hover("row", |s| s.visible())
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.stop(id, window, cx);
            }));

        let hover = theme.list_hover;
        let selector = format!("session-{tag}");
        let row = control_with_id(SharedString::from(selector.clone()), Role::ListItem, label.clone())
            .debug_selector(move || selector.clone())
            .group("row")
            .h(rems_from_px(42.))
            .pl_2()
            .pr_1()
            .gap_2()
            .flex()
            .items_center()
            .rounded(theme.radius)
            .text_sm()
            .hover(move |s| s.bg(hover))
            .when(active, |s| s.bg(theme.sidebar_accent).text_color(theme.sidebar_accent_foreground))
            // Open elsewhere or nowhere: dimmed, not gone (S1, W3, P15 in
            // the archive). Every window has the same list; its own
            // sessions stand out in it.
            .when(foreign && !away, |s| s.opacity(0.6))
            .when(away, |s| s.opacity(0.45))
            // The keyboard's row, the way the library's lists mark it.
            .when(at_cursor && !active, |s| s.bg(theme.list_active))
            .when(at_cursor, |s| s.border_1().border_color(theme.list_active_border))
            // Where a dragged row would land; after the last row of a section
            // the line is under it, since the next row is in the other one.
            .when(self.drop_index == Some(Slot { index, pinned: info.pinned }), |s| {
                s.border_t_2().border_color(theme.drop_target)
            })
            .when(
                index + 1 == section_end && self.drop_index == Some(Slot { index: section_end, pinned: info.pinned }),
                |s| s.border_b_2().border_color(theme.drop_target),
            )
            .when_some(tooltip, |row, tooltip| {
                row.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            })
            .child(div().w(rems_from_px(10.)).flex_none().flex().justify_center().map(|slot| match dictating {
                Some(dictating) => slot.child(dictating),
                None => slot.children(dot),
            }))
            .child(text)
            .children(
                where_label.map(|label| div().flex_none().text_xs().text_color(theme.muted_foreground).child(label)),
            )
            .children(bring.map(|button| {
                let selector = format!("bring-{tag}");
                div().flex_none().debug_selector(move || selector.clone()).child(button)
            }))
            .child(stop)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.cursor = Some(id);
                if event.click_count() == 2 {
                    this.start_rename(id, window, cx);
                } else {
                    this.show(id, cx);
                }
            }))
            // One gesture, two destinations: another row moves it within the
            // list; the layout takes it like a tab (S2).
            .on_drag(Dragged::Session(id), {
                let ghost = label.clone();
                move |drag, _, _, cx| {
                    let dragged = *drag;
                    shell::shell(cx).update(cx, |shell, _| shell.begin_drag(dragged));
                    let ghost = ghost.clone();
                    cx.new(|_| RowGhost(ghost))
                }
            })
            // A row dropped on a row joins that row's section (D115).
            .on_drag_move({
                let pinned = info.pinned;
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| {
                    let (b, p) = (event.bounds, event.event.position);
                    let at = if p.y < b.center().y { index } else { index + 1 };
                    this.track_drop(event, Slot { index: at, pinned }, cx);
                })
            })
            .on_drop({
                let pinned = info.pinned;
                cx.listener(move |this, drag: &Dragged, _, cx| this.drop_row(drag, Slot { index, pinned }, cx))
            })
            .context_menu({
                let pin_label = if info.pinned { t!("session-unpin") } else { t!("session-pin") };
                move |menu, _, cx| {
                    let mut menu = menu
                        .item(PopupMenuItem::new(pin_label.clone()).action(Box::new(TogglePin)))
                        .separator()
                        .item(PopupMenuItem::new(t!("session-rename")).action(Box::new(Rename)))
                        .item(PopupMenuItem::new(t!("session-reset-name")).action(Box::new(ResetName)))
                        .separator();
                    if foreign {
                        menu = menu.item(PopupMenuItem::new(t!("session-bring-here")).on_click(move |_, _, cx| {
                            shell::later(cx, move |shell, cx| shell.show_at(id, molf_layout::Place::Window(here), cx))
                        }));
                    }
                    // Every other window but this one and the one the session is
                    // in, as they are when the menu opens.
                    let targets: Vec<(u32, molf_layout::WindowId)> = {
                        let shell = shell::shell(cx);
                        let shell = shell.read(cx);
                        let current = shell.window_of_session(id);
                        shell
                            .model()
                            .windows()
                            .iter()
                            .filter(|w| w.id != here && Some(w.id) != current)
                            .map(|w| (w.number, w.id))
                            .collect()
                    };
                    for (number, target) in targets {
                        menu = menu.item(PopupMenuItem::new(t!("move-to-window", n = number)).on_click(
                            move |_, _, cx| {
                                shell::later(cx, move |shell, cx| {
                                    shell.show_at(id, molf_layout::Place::Window(target), cx)
                                })
                            },
                        ));
                    }
                    menu.item(PopupMenuItem::new(t!("session-open-in-new-window")).action(Box::new(OpenInNewWindow)))
                        .separator()
                        .item(PopupMenuItem::new(t!("session-stop")).action(Box::new(Stop)))
                }
            });
        // The menu's commands act on the cursor: a right click puts it here.
        div()
            .on_mouse_down(
                gpui_kit::MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    this.cursor = Some(id);
                    cx.notify();
                }),
            )
            .child(row)
            .into_any_element()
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
            (self.sections(focused, shell, cx), self.foot(shell, cx))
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
            .on_action(cx.listener(|this, _: &TogglePin, _, cx| {
                this.with_cursor(cx, |_, s, cx| shell::later(cx, move |shell, cx| shell.toggle_pin(s, cx)))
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
            // split beside the list instead of pinning (D115). GPUI gives a
            // drop to the innermost taker only, so a row or a head under the
            // pointer comes first. A tab is handed to the list's group as it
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

/// What keeps a computer from being served, as its foot line says it
/// (D211). This machine's own connecting and failing are the window's
/// status bar's to say: the window has nothing else to show then.
#[derive(Clone, Debug)]
enum Trouble {
    Connecting,
    Offline,
    Stopped,
    /// No `molf-server` of this build there (D202); what `uname -sm` says.
    NeedsServer {
        platform: String,
        path: String,
    },
    /// A daemon of another build there, with this many sessions (D223).
    OtherBuild {
        sessions: Option<usize>,
    },
    /// `ssh` was not let in (D213); what it said.
    SignIn {
        failure: Failure,
    },
    /// This build's server on its way over (D212), percent.
    Installing {
        done: u8,
        path: String,
    },
}

impl Trouble {
    fn of(shell: &Shell, computer: Computer) -> Option<Self> {
        let far = computer != HERE;
        let rows = shell.sessions().iter().any(|(k, _)| k.computer == computer);
        Some(match shell.link_state_of(computer) {
            LinkState::Connecting if far && !rows => Trouble::Connecting,
            LinkState::Reconnecting if far && !rows => Trouble::Offline,
            LinkState::Stopped => Trouble::Stopped,
            LinkState::Refused(Refusal::ServerMissing { platform, path, .. }) => {
                Trouble::NeedsServer { platform: platform.clone(), path: path.clone() }
            }
            LinkState::Refused(Refusal::OtherBuild { sessions, .. }) => Trouble::OtherBuild { sessions: *sessions },
            LinkState::SignInFailed(failure) => Trouble::SignIn { failure: failure.clone() },
            LinkState::Installing { done, missing: Refusal::ServerMissing { path, .. } } => {
                Trouble::Installing { done: *done, path: path.clone() }
            }
            _ => return None,
        })
    }

    fn word(&self) -> String {
        match self {
            Trouble::Connecting => t!("computer-connecting"),
            Trouble::Offline => t!("computer-cant-reach"),
            Trouble::Stopped => t!("computer-stopped"),
            Trouble::NeedsServer { platform, .. } => t!("computer-needs-molf", os = os_of(platform)),
            Trouble::OtherBuild { .. } => t!("computer-version-mismatch"),
            Trouble::SignIn { .. } => t!("computer-sign-in-failed"),
            Trouble::Installing { .. } => t!("computer-installing"),
        }
    }
}

/// The system in what `uname -sm` says, as people call it.
fn os_of(platform: &str) -> String {
    match platform.split_whitespace().next().unwrap_or_default() {
        "Darwin" => "macOS".to_string(),
        other => other.to_string(),
    }
}

/// What a foot line's popover says and offers.
fn trouble_details(
    computer: Computer,
    trouble: &Trouble,
    list: gpui_kit::WeakEntity<SessionList>,
    cx: &mut Context<gpui_kit::component::popover::PopoverState>,
) -> AnyElement {
    let theme: &Theme = cx.theme();
    let host = shell::shell(cx).read(cx).computer_name(computer);
    let close = {
        let list = list.clone();
        move |cx: &mut App| {
            let _ = list.update(cx, |this, cx| {
                this.open_line = None;
                cx.notify();
            });
        }
    };
    let retry = |id: &str, label: String, replace: bool| {
        let close = close.clone();
        let id = format!("{id}-{computer}");
        Button::new(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .label(label)
            .small()
            .primary()
            .on_click(move |_, _, cx| {
                close(cx);
                shell::later(cx, move |shell, cx| shell.retry_computer(computer, replace, cx));
            })
    };
    let (title, body, command, actions): (String, Vec<String>, Option<String>, Vec<Button>) = match trouble {
        Trouble::Connecting => (t!("computer-connecting-to", host = host.as_str()), Vec::new(), None, Vec::new()),
        // What ssh said, as it said it, and how hard molf is trying (D222).
        Trouble::Offline => {
            let (failure, tries) = {
                let shell = shell::shell(cx).read(cx);
                let (failure, tries) = shell.unreachable(computer);
                (failure.cloned(), tries)
            };
            let tried = if tries >= super::computer::line::QUICK_TRIES {
                t!("computer-tried", count = tries)
            } else {
                t!("computer-offline-body")
            };
            // `ssh`'s words go in the block below; molf's own reason is a
            // sentence of the body, before how hard it is trying.
            let said = failure.as_ref().and_then(|f| f.said()).map(str::to_string);
            let body = match failure.filter(|f| f.said().is_none()) {
                Some(ours) => vec![ours.describe(), tried],
                None => vec![tried],
            };
            let settings = Button::new(SharedString::from(format!("computer-settings-{computer}")))
                .debug_selector(move || format!("computer-settings-{computer}"))
                .label(t!("computer-settings"))
                .small()
                .ghost()
                .on_click({
                    let close = close.clone();
                    move |_, _, cx| {
                        close(cx);
                        crate::gui::settings::open_on(
                            Some(crate::gui::settings::Section::Computer),
                            Some(computer),
                            cx,
                        );
                    }
                });
            (
                t!("computer-cant-reach-title", host = host.as_str()),
                body,
                said,
                vec![settings, retry("computer-reconnect", t!("computer-retry"), false)],
            )
        }
        Trouble::Stopped => (
            t!("computer-stopped-title", host = host.as_str()),
            Vec::new(),
            None,
            vec![retry("computer-start", t!("computer-start"), false)],
        ),
        // Only where it goes, not a command: what this machine has does not
        // run there (one that would was put there already, D212), and the
        // server for that system comes from wherever the person gets molf.
        Trouble::NeedsServer { platform, path } => (
            t!("computer-needs-molf-title", host = host.as_str(), os = os_of(platform)),
            vec![t!("computer-needs-molf-body", os = os_of(platform))],
            Some(path.clone()),
            vec![retry("computer-retry", t!("computer-retry"), false)],
        ),
        Trouble::Installing { path, .. } => {
            (t!("computer-installing-title", host = host.as_str()), vec![path.clone()], None, Vec::new())
        }
        // What ssh said is data, not a sentence of ours: shown as it is,
        // the way a terminal would have shown it.
        Trouble::SignIn { failure } => (
            t!("computer-sign-in-title", host = host.as_str()),
            failure.said().is_none().then(|| failure.describe()).into_iter().collect(),
            failure.said().map(str::to_string),
            vec![retry("computer-retry", t!("computer-retry"), false)],
        ),
        Trouble::OtherBuild { sessions } => (
            t!("computer-restart-title", host = host.as_str()),
            vec![restart_body(*sessions)],
            None,
            vec![
                Button::new(SharedString::from(format!("computer-not-now-{computer}")))
                    .debug_selector(move || format!("computer-not-now-{computer}"))
                    .label(t!("computer-not-now"))
                    .small()
                    .ghost()
                    .on_click({
                        let close = close.clone();
                        move |_, _, cx| close(cx)
                    }),
                {
                    let close = close.clone();
                    Button::new(SharedString::from(format!("computer-restart-{computer}")))
                        .debug_selector(move || format!("computer-restart-{computer}"))
                        .label(t!("computer-restart"))
                        .small()
                        .danger()
                        .on_click(move |_, _, cx| {
                            close(cx);
                            shell::later(cx, move |shell, cx| shell.retry_computer(computer, true, cx));
                        })
                },
            ],
        ),
    };
    let copy = command.clone().filter(|_| matches!(trouble, Trouble::NeedsServer { .. })).map(|command| {
        Button::new(SharedString::from(format!("computer-copy-{computer}")))
            .label(t!("computer-copy"))
            .small()
            .ghost()
            .on_click(move |_, _, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(command.clone())))
    });
    v_flex()
        .w(rems_from_px(280.))
        .gap_3()
        .child(
            v_flex()
                .gap_1()
                .child(div().text_sm().text_color(theme.foreground).child(SharedString::from(title)))
                .children(
                    body.into_iter()
                        .map(|body| div().text_xs().text_color(theme.muted_foreground).child(SharedString::from(body))),
                ),
        )
        .children(command.map(|command| {
            div()
                .p_2()
                .rounded(theme.radius)
                .bg(theme.secondary)
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .child(SharedString::from(command))
        }))
        .when(!actions.is_empty() || copy.is_some(), |d| {
            d.child(gpui_kit::component::h_flex().gap_2().justify_end().children(copy).children(actions))
        })
        .into_any_element()
}

/// What restarting a daemon of another build there costs, in sessions
/// counted by its processes (D223).
pub(crate) fn restart_body(sessions: Option<usize>) -> String {
    match sessions {
        Some(count) => t!("computer-restart-body", count = count),
        None => t!("computer-restart-body-unknown"),
    }
}
