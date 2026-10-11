//! The session list beside the layout (S1–S3, W10): one list for every
//! window, in the daemons' order. The window shows it and sends gestures as
//! calls; the order and the names change only by a person or a reliable
//! event of an agent.
//!
//! With one computer the list is as it always was: Pinned, then Sessions.
//! With more, a section per computer, this machine's first (plan/remote.md):
//! its name and how its line stands in the head, which folds it; inside, the
//! pinned rows first, a thin line, the others — three levels of heads would
//! be noise, and order and pinning stay each daemon's (D115, D123).

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, Theme, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{DialogButtonProps, DialogFooter},
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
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
    control::control_with_id,
    link::Refusal,
    shell::{self, Dragged, LinkState, Shell},
    table::{Computer, HERE, Key, key},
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
    /// Where a row being moved would land: in this computer's list, before
    /// this index, in the part that is pinned or not (D115).
    drop_index: Option<Slot>,
    _subscription: Subscription,
}

/// A place in one computer's list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Slot {
    computer: Computer,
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

    /// Through the rows as they are shown: a folded computer's are not.
    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let shown: Vec<Key> =
            shell.sessions().into_iter().map(|(k, _)| k).filter(|k| !shell.folded(k.computer)).collect();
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
    /// `fallback` when it said nothing. Only within its own computer: a
    /// session lives on its machine, and a row let go in another
    /// computer's section goes back where it was.
    fn drop_row(&mut self, drag: &Dragged, fallback: Slot, cx: &mut Context<Self>) {
        let Dragged::Session(session) = *drag else { return };
        let Slot { computer, index: to, pinned } = self.drop_index.take().unwrap_or(fallback);
        shell::shell(cx).update(cx, |shell, _| shell.take_drag());
        // Where it was let go decides, not where the line last stood.
        if computer != session.computer || fallback.computer != session.computer {
            return cx.notify();
        }
        shell::later(cx, move |shell, cx| {
            // A session that ended while it was dragged has no place
            // to move from, and nothing to ask the daemon.
            let Some(from) = shell.position(session) else { return };
            // `to` counts the row being moved; the daemon's index is
            // after it is taken out.
            let index = if to > from { to - 1 } else { to };
            shell.reorder(session, index, pinned, cx);
        });
        cx.notify();
    }

    /// Where a row goes when dropped on this: `target`, while the pointer
    /// is over it.
    fn track_drop(&mut self, event: &DragMoveEvent<Dragged>, target: Slot, cx: &mut Context<Self>) {
        let Dragged::Session(dragged) = *event.drag(cx) else { return };
        if !event.bounds.contains(&event.event.position) {
            return;
        }
        // Over another computer's section there is no place for it.
        let slot = (dragged.computer == target.computer).then_some(target);
        if self.drop_index != slot {
            self.drop_index = slot;
            cx.notify();
        }
    }

    /// The head of a section (D115): its name and how many rows it holds. A
    /// row dropped on it joins the section at the boundary — the end of the
    /// pinned rows, the start of the others.
    fn section_head(&self, pinned: bool, count: usize, boundary: usize, cx: &Context<Self>) -> AnyElement {
        let theme: &Theme = cx.theme();
        let target = Slot { computer: HERE, index: boundary, pinned };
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
    fn pinned_placeholder(&self, computer: Computer, cx: &Context<Self>) -> AnyElement {
        let theme: &Theme = cx.theme();
        let target = Slot { computer, index: 0, pinned: true };
        div()
            .id(("pinned-empty", computer as u64))
            .debug_selector(
                move || if computer == HERE { "pinned-empty".into() } else { format!("pinned-empty-{computer}") },
            )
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

    /// This machine alone: two sections (D115), the pinned rows first, then
    /// the others, each under its head; the boundary is one index.
    fn one_computer(&self, focused: bool, shell: &Shell, cx: &Context<Self>) -> Vec<AnyElement> {
        let sessions = shell.sessions_of(HERE);
        let pinned = shell.pinned_count(HERE);
        let mut rows = vec![self.section_head(true, pinned, pinned, cx)];
        if pinned == 0 {
            rows.push(self.pinned_placeholder(HERE, cx));
        }
        for (i, info) in sessions.iter().enumerate() {
            if i == pinned {
                rows.push(self.section_head(false, sessions.len() - pinned, pinned, cx));
            }
            let section_end = if info.pinned { pinned } else { sessions.len() };
            // Shown here, in another window, or nowhere: the layout's
            // knowledge; everything else is the daemon's.
            let place = shell.model().whereabouts(key(HERE, info.id), self.window);
            rows.push(self.row(HERE, i, section_end, info, place, focused, shell, cx));
        }
        if sessions.len() == pinned {
            rows.push(self.section_head(false, 0, pinned, cx));
        }
        rows
    }

    /// One computer of several: its head, and unless folded its rows — the
    /// pinned first, a thin line, the others. No pinned rows, no line; while
    /// a row of this computer is dragged, a dashed place to pin it (D158).
    fn computer_section(
        &self,
        computer: Computer,
        focused: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = vec![self.computer_head(computer, shell, cx)];
        if shell.folded(computer) {
            return rows;
        }
        if let LinkState::Refused(refusal) = shell.link_state_of(computer) {
            rows.push(self.refusal(computer, refusal, shell, cx));
        }
        let sessions = shell.sessions_of(computer);
        let pinned = shell.pinned_count(computer);
        let dragging_here = matches!(shell.drag(), Some(Dragged::Session(s)) if s.computer == computer);
        if pinned == 0 && dragging_here {
            rows.push(self.pinned_placeholder(computer, cx));
        }
        for (i, info) in sessions.iter().enumerate() {
            if i == pinned && pinned > 0 {
                rows.push(self.pinned_line(cx));
            }
            let section_end = if info.pinned { pinned } else { sessions.len() };
            let place = shell.model().whereabouts(key(computer, info.id), self.window);
            rows.push(self.row(computer, i, section_end, info, place, focused, shell, cx));
        }
        rows
    }

    /// The thin line between a computer's pinned rows and the others.
    fn pinned_line(&self, cx: &Context<Self>) -> AnyElement {
        let theme: &Theme = cx.theme();
        div().mx_2().my_1().h(px(1.)).bg(theme.border).into_any_element()
    }

    /// A computer's head: its name and how its line stands, in words; a
    /// click folds it. Another computer's has a menu on hover — taking it
    /// out of the window is rare and kept behind ⋮ (plan/remote.md). A row
    /// dropped on the head joins the end of its pinned rows, as on the
    /// Pinned head of a single list.
    fn computer_head(&self, computer: Computer, shell: &Shell, cx: &Context<Self>) -> AnyElement {
        let theme: &Theme = cx.theme();
        let name = shell.computer_name(computer);
        let state = state_words(shell.link_state_of(computer));
        let away = state.is_some();
        let folded = shell.folded(computer);
        let target = Slot { computer, index: shell.pinned_count(computer), pinned: true };
        let dragging_other = matches!(shell.drag(), Some(Dragged::Session(s)) if s.computer != computer);
        let selector = format!("computer-{computer}");
        let menu = (computer != HERE).then(|| {
            Button::new(SharedString::from(format!("computer-menu-{computer}")))
                .icon(IconName::EllipsisVertical)
                .ghost()
                .xsmall()
                .accessibility_label(t!("computer-menu"))
                .invisible()
                .group_hover("computer-head", |s| s.visible())
                .dropdown_menu(move |menu, _, _| {
                    menu.item(PopupMenuItem::new(t!("computer-remove")).on_click(move |_, _, cx| {
                        shell::later(cx, move |shell, cx| shell.remove_computer(computer, cx))
                    }))
                })
        });
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .group("computer-head")
            .flex()
            .items_center()
            .gap_2()
            .h(rems_from_px(28.))
            .px_2()
            .mt_1()
            .rounded(theme.radius)
            .text_xs()
            .text_color(theme.muted_foreground)
            .when(away, |s| s.opacity(0.6))
            .when(self.drop_index == Some(target), |s| s.bg(theme.drop_target))
            .when(dragging_other, |s| s.cursor(gpui_kit::CursorStyle::OperationNotAllowed))
            .child(
                gpui_kit::component::Icon::new(if folded { IconName::ChevronRight } else { IconName::ChevronDown })
                    .xsmall(),
            )
            .child(
                div()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(SharedString::from(name)),
            )
            .children(state.map(|state| div().flex_1().overflow_hidden().text_ellipsis().child(state)))
            .when(!away, |s| s.child(div().flex_1()))
            // The menu's own click is not the head's: it opens the menu and
            // folds nothing.
            .children(menu.map(|menu| {
                div().id(("computer-menu-slot", computer as u64)).on_click(|_, _, cx| cx.stop_propagation()).child(menu)
            }))
            .on_click(move |_, _, cx| shell::later(cx, move |shell, cx| shell.toggle_folded(computer, cx)))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| this.track_drop(event, target, cx)),
            )
            .on_drop(cx.listener(move |this, drag: &Dragged, _, cx| this.drop_row(drag, target, cx)))
            .into_any_element()
    }

    /// What is needed before another computer can be served (D202, D204).
    fn refusal(&self, computer: Computer, refusal: &Refusal, shell: &Shell, cx: &Context<Self>) -> AnyElement {
        let theme: &Theme = cx.theme();
        let name = shell.computer_name(computer);
        let (text, action): (String, Button) = match refusal {
            Refusal::ServerMissing { build, platform, path } => (
                t!(
                    "computer-server-missing",
                    host = name.as_str(),
                    build = build.as_str(),
                    platform = platform.as_str(),
                    path = path.as_str()
                ),
                Button::new(SharedString::from(format!("computer-retry-{computer}")))
                    .label(t!("computer-retry"))
                    .xsmall()
                    .on_click(move |_, _, cx| shell::later(cx, move |shell, _| shell.retry_computer(computer, false))),
            ),
            Refusal::OtherBuild { daemon, this } => (
                t!("remote-build-mismatch", host = name.as_str(), daemon = daemon.as_str(), this = this.as_str()),
                Button::new(SharedString::from(format!("computer-replace-{computer}")))
                    .label(t!("computer-restart-daemon"))
                    .danger()
                    .xsmall()
                    .on_click(move |_, _, cx| shell::later(cx, move |shell, _| shell.retry_computer(computer, true))),
            ),
        };
        v_flex()
            .mx_1()
            .p_2()
            .gap_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .text_xs()
            .child(div().text_color(theme.foreground).child(SharedString::from(text)))
            .child(div().flex().child(action))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        computer: Computer,
        index: usize,
        section_end: usize,
        info: &SessionInfo,
        place: Whereabouts,
        focused: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme: &Theme = cx.theme();
        let id = key(computer, info.id);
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
        // Two lines: the name, and under it the folder (S1).
        let text = v_flex().flex_1().min_w_0().gap(px(1.)).child(name).child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(SharedString::from(cwd)),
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
            .when(foreign, |s| s.opacity(0.6))
            // The keyboard's row, the way the library's lists mark it.
            .when(at_cursor && !active, |s| s.bg(theme.list_active))
            .when(at_cursor, |s| s.border_1().border_color(theme.list_active_border))
            // Where a dragged row would land; after the last row of a section
            // the line is under it, since the next row is in the other one.
            .when(self.drop_index == Some(Slot { computer, index, pinned: info.pinned }), |s| {
                s.border_t_2().border_color(theme.drop_target)
            })
            .when(
                index + 1 == section_end
                    && self.drop_index == Some(Slot { computer, index: section_end, pinned: info.pinned }),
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
                    this.track_drop(event, Slot { computer, index: at, pinned }, cx);
                })
            })
            .on_drop({
                let pinned = info.pinned;
                cx.listener(move |this, drag: &Dragged, _, cx| {
                    this.drop_row(drag, Slot { computer, index, pinned }, cx)
                })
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
        let rows: Vec<AnyElement> = {
            let shell = shell::shell(cx);
            let shell = shell.read(cx);
            let computers = shell.computers();
            if computers.len() == 1 {
                self.one_computer(focused, shell, cx)
            } else {
                computers.into_iter().flat_map(|computer| self.computer_section(computer, focused, shell, cx)).collect()
            }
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

/// How a computer's line stands, in words for its head; nothing when it is
/// simply there.
fn state_words(state: &LinkState) -> Option<SharedString> {
    let words = match state {
        LinkState::Connected => return None,
        LinkState::Connecting => t!("computer-connecting"),
        LinkState::Reconnecting => t!("computer-unreachable"),
        LinkState::Failed(_) => t!("computer-failed"),
        LinkState::SeatTaken => t!("computer-seat-taken"),
        LinkState::NoSessionList(_) => t!("computer-no-list"),
        LinkState::Stopped => t!("computer-stopped"),
        LinkState::Refused(Refusal::ServerMissing { .. }) => t!("computer-server-missing-short"),
        LinkState::Refused(Refusal::OtherBuild { .. }) => t!("computer-other-build"),
    };
    Some(words.into())
}
