//! One row of the list (S1): a session's name and folder, its agent's
//! state, where it is open, and what a click, a drag and a right click do to
//! it. Two lines, the state's glyph before them (D289).

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    input::Input,
    menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{AnyElement, App, ClickEvent, Context, DragMoveEvent, Role, SharedString, Window, div, prelude::*, px};
use molf_keymap::actions::sessions::*;
use molf_layout::Whereabouts;
use molf_proto::SessionInfo;

use super::{SessionList, Slot};
use crate::gui::look::{self, AgentLook};
use crate::gui::scale::rems_from_px;
use crate::gui::{
    control::control_with_id,
    ports::Forwarding,
    shell::{self, Dragged, Shell},
    table::{Key, LOCAL},
};
use crate::t;

/// How many of a session's ports its row shows: a dev server and its
/// helpers fit, a session listening on a dozen is not drawn as a dozen.
const SHOWN_PORTS: usize = 3;

/// The mark beside a port: Lucide's `arrow-up-right`, "opens elsewhere".
const OPEN: &str = "icons/arrow-up-right.svg";

/// The size of that mark, and of the × that takes its place (D430).
const PORT_GLYPH: f32 = 10.;

/// The group a port's chip is to its × (D430): every chip names it, and
/// GPUI asks the innermost one being drawn.
const PORT_CHIP: &str = "port-chip";

/// What a dragged row shows under the cursor.
struct RowGhost(SharedString);

impl Render for RowGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chrome = look::Chrome::of(cx.theme());
        div()
            .px(rems_from_px(10.))
            .py(rems_from_px(5.))
            .rounded(rems_from_px(look::ROW_RADIUS))
            .bg(chrome.raised)
            .text_color(chrome.text)
            .text_size(rems_from_px(look::TEXT_BODY))
            .child(self.0.clone())
    }
}

/// A session as its folder lays it out.
pub(super) struct Row<'a> {
    pub key: Key,
    /// Its place in the person's order.
    pub index: usize,
    /// The folder of the list it is shown in, by its place there (S12).
    pub group: usize,
    /// The place in the order of the row shown under it in the same group.
    /// When that is not the very next place — the last row of a group, or
    /// a row of another project in between — a drop just after this row
    /// draws its line under it: no row below would draw it.
    pub next: Option<usize>,
    pub info: &'a SessionInfo,
    /// Shown here, in another window, or nowhere — the layout's knowledge.
    pub place: Whereabouts,
}

/// Where a row's session is when it is not on view here.
#[derive(Clone, Copy)]
struct Away {
    /// Open in no window: dimmed.
    hidden: bool,
    /// Open in another window, by its number.
    other: Option<u32>,
}

impl Away {
    /// Open elsewhere or nowhere: the row is not this window's own.
    fn foreign(self) -> bool {
        self.hidden || self.other.is_some()
    }
}

/// A selector a test can name: this machine's sessions by their id as ever,
/// another host's with its number before it.
fn tag(id: Key) -> String {
    if id.host == LOCAL { format!("{}", id.id) } else { format!("{}-{}", id.host, id.id) }
}

impl SessionList {
    pub(super) fn row(&self, row: Row, focused: bool, shell: &Shell, cx: &Context<Self>) -> AnyElement {
        let Row { key: id, index, group, next, info, place } = row;
        let theme: &Theme = cx.theme();
        let tag = tag(id);
        // Open in no window: dimmed; in another: its number; the active tab
        // of this window: marked.
        let (away_from_here, active) = match place {
            Whereabouts::Hidden => (Away { hidden: true, other: None }, false),
            Whereabouts::Here { selected } => (Away { hidden: false, other: None }, selected),
            Whereabouts::Elsewhere { number } => (Away { hidden: false, other: Some(number) }, false),
        };
        let foreign = away_from_here.foreign();
        let at_cursor = focused && self.cursor == Some(id);
        let label: SharedString = info.name.clone().into();
        // Away: the rows stay where they were, faded, and say so; the
        // terminal says it once more with what to do (D211).
        let away = !shell.connected_to(id.host);
        let cwd = info.cwd.display_from(shell.home_of(id.host));
        // The folder is on the row itself; the tooltip adds the terminal's
        // title, and only when it says something else — a shell's title is
        // often its folder again.
        let tooltip: Option<SharedString> =
            (!info.title.is_empty() && info.title != cwd).then(|| info.title.clone().into());
        let chrome = look::Chrome::of(theme);
        let state = AgentLook::of(info);
        let glyph = state.glyph(&chrome, 14., format!("row-glyph-{tag}"));
        // Where dictated text will go (V5), as on its tab: in the agent's
        // place for the few seconds it lasts.
        let dictating = shell
            .dictation()
            .filter(|dictation| dictation.target.session == id)
            .map(|dictation| crate::gui::voice::target_dot(dictation, cx));

        let hover = chrome.hover();
        // The session in front here keeps its raised fill under the pointer
        // too: the hover's lighter one took it away as the pointer came.
        let fill = if active { chrome.raised } else { hover };
        // Bring here and Stop, laid over the row's end under the pointer
        // (D425): laid out always, if unseen, they took a third of a
        // narrow row from the name.
        let actions = look::hover_actions(
            self.hovered_fill(fill, shell, &chrome),
            self.row_actions(id, &tag, away_from_here, cx),
        )
        .invisible()
        .group_hover("row", |s| s.visible());
        let list = cx.entity().downgrade();
        let held = list.clone();
        let selector = format!("session-{tag}");
        let row = control_with_id(SharedString::from(selector.clone()), Role::ListItem, label.clone())
            .debug_selector(move || selector.clone())
            .group("row")
            .relative()
            .h(rems_from_px(look::ROW_HEIGHT))
            .pl(rems_from_px(8.))
            .pr(rems_from_px(4.))
            .flex()
            .items_center()
            .rounded(rems_from_px(look::ROW_RADIUS))
            // Kept even unmarked, so the keyboard's ring moves nothing.
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .text_size(rems_from_px(look::TEXT_BODY))
            .text_color(chrome.text)
            // The session in front here: the raised fill, no edge (D289).
            .map(|s| if active { s.bg(chrome.raised) } else { s.hover(move |s| s.bg(hover)) })
            // The keyboard's row: a ring of the focus colour (D289).
            .when(at_cursor, |s| s.border_color(chrome.focus_ring()))
            // Where a dragged row would land; after the last row of a group
            // the line is under it, since the next row is in another one.
            .when(self.drop_index == Some(Slot { index, group }), |s| s.border_t_2().border_color(theme.drop_target))
            .when(next != Some(index + 1) && self.drop_index == Some(Slot { index: index + 1, group }), |s| {
                s.border_b_2().border_color(theme.drop_target)
            })
            .when_some(tooltip, |row, tooltip| {
                row.tooltip(move |window, cx| match super::tooltips_held(&held, cx) {
                    true => super::nothing(cx),
                    false => Tooltip::new(tooltip.clone()).build(window, cx),
                })
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(rems_from_px(10.))
                    // Open elsewhere or nowhere: dimmed, not gone (S1, W3,
                    // P15 in the archive). Every window has the same list;
                    // its own sessions stand out in it. What the row says
                    // is dimmed, not the row: its fill under the pointer is
                    // every item's (D350).
                    .when(foreign && !away, |s| s.opacity(look::DIMMED))
                    .when(away, |s| s.opacity(look::AWAY))
                    .child(div().w(rems_from_px(16.)).flex_none().flex().justify_center().map(|slot| match dictating {
                        Some(dictating) => slot.child(dictating),
                        None => slot.child(glyph),
                    }))
                    .child(self.row_text(id, info, &cwd, away, away_from_here, state, shell, cx))
                    // Lines changed in its repository, while a Changes
                    // panel is open (D300).
                    .children(crate::gui::changes::badge(id, cx)),
            )
            .child(actions)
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
            // A row dropped on a row goes beside it in the order.
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<Dragged>, _, cx| {
                let (b, p) = (event.bounds, event.event.position);
                let at = if p.y < b.center().y { index } else { index + 1 };
                this.track_drop(event, Slot { index: at, group }, cx);
            }))
            .on_drop(cx.listener(move |this, drag: &Dragged, _, cx| this.drop_row(drag, Slot { index, group }, cx)))
            .context_menu({
                let here = self.window;
                move |menu, _, cx| {
                    super::menu_opened(&list, cx);
                    row_menu(menu, id, here, foreign, cx)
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

    /// Two lines (D289): the name — or the field renaming it — with how long
    /// its agent has been as it is, and under it the folder's tail, the
    /// host when it is another one (D211) and where the session is when not
    /// here; an agent waiting for the person says that instead of the
    /// folder, in the colour of it. Where it is stood at the row's end and
    /// cut a narrow row's name to three letters (D425): under the name the
    /// folder gives way to it instead.
    #[allow(clippy::too_many_arguments, reason = "a row's parts, each read once")]
    fn row_text(
        &self,
        id: Key,
        info: &SessionInfo,
        cwd: &str,
        away: bool,
        place: Away,
        state: AgentLook,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let chrome = look::Chrome::of(cx.theme());
        let name: AnyElement = match self.editing.as_ref().filter(|e| e.session == id) {
            Some(editing) => Input::new(&editing.input).xsmall().appearance(false).into_any_element(),
            None => {
                let selector = format!("session-name-{}", tag(id));
                div()
                    .debug_selector(move || selector.clone())
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(SharedString::from(info.name.clone()))
                    .into_any_element()
            }
        };
        let small = rems_from_px(look::TEXT_SMALL);
        let ago = shell.since(id).map(|at| look::ago(at.elapsed()));
        // The name keeps its floor beside how long, not the two together:
        // the floor was the column's and the age took part of it.
        let floor = look::name_floor_beside(&info.name, ago.as_deref());
        let since = ago.map(|ago| {
            div()
                .debug_selector(move || format!("session-age-{}", tag(id)))
                .flex_none()
                .text_size(small)
                .text_color(chrome.muted)
                .child(SharedString::from(ago))
        });
        let host = shell.far_name(id.host).filter(|_| shell.remote_hosts() > 1);
        let ports = if away { Vec::new() } else { self.port_chips(id, info, shell, cx) };
        // Where the session is when it is not here: another window, or none.
        let elsewhere: Option<SharedString> = match (place.other, place.hidden) {
            (Some(number), _) => Some(t!("session-in-window", n = number).into()),
            (None, true) => Some(t!("session-not-open").into()),
            _ => None,
        };
        let under: AnyElement = match (away, state) {
            (true, _) => div().child(SharedString::from(t!("session-offline"))).into_any_element(),
            (false, AgentLook::NeedsYou) => div()
                .text_color(chrome.needs_you)
                .child(SharedString::from(t!("agent-state-needs-you")))
                .into_any_element(),
            (false, _) => div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .child(SharedString::from(look::folder_tail(cwd)))
                .into_any_element(),
        };
        v_flex()
            .flex_1()
            // What stands at the row's end — a badge of changed lines — is
            // cut before the name goes below its floor.
            .min_w(floor)
            .gap(px(2.))
            .child(gpui_kit::component::h_flex().gap(rems_from_px(8.)).items_center().child(name).children(since))
            .child(
                gpui_kit::component::h_flex()
                    .gap(rems_from_px(8.))
                    .text_size(small)
                    .text_color(chrome.muted)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(under)
                    .children(ports)
                    .children(host.map(|host| div().flex_none().child(SharedString::from(host))))
                    .children(
                        elsewhere
                            .map(|label| div().debug_selector(|| "session-elsewhere".into()).flex_none().child(label)),
                    ),
            )
    }

    /// The ports the session listens on (D330), lowest first, a few of
    /// them: each a click away from the browser — another host's forwarded
    /// first (D331). A forwarded one is in the focus colour; "Stop
    /// forwarding" is in the row's menu. Under the pointer the arrow gives
    /// its place to a × that stops the server (D430).
    fn port_chips(&self, id: Key, info: &SessionInfo, shell: &Shell, cx: &Context<Self>) -> Vec<AnyElement> {
        let chrome = look::Chrome::of(cx.theme());
        let here = shell.far_name(id.host).is_none();
        let hover = chrome.hover();
        // Only a host the window hears can be asked to stop anything; one
        // that is away shows no chips at all (`row_text`).
        let stoppable = shell.connected_to(id.host);
        info.ports()
            .iter()
            .take(SHOWN_PORTS)
            .map(|&port| {
                let number = port.to_string();
                let forwarding = shell.forwarding(id.host, port);
                let label = match (here, forwarding) {
                    (true, _) => t!("port-open", port = number.as_str()),
                    (false, None) => t!("port-forward-open", port = number.as_str()),
                    (false, Some(Forwarding::Opening)) => t!("port-forwarding", port = number.as_str()),
                    (false, Some(Forwarding::Open(local))) => t!("port-forwarded", local = local.to_string()),
                };
                let lit = matches!(forwarding, Some(Forwarding::Open(_)));
                let selector = format!("port-{}-{port}", tag(id));
                let tooltip: SharedString = label.clone().into();
                let host = id.host;
                control_with_id(SharedString::from(selector.clone()), Role::Button, label)
                    .debug_selector(move || selector.clone())
                    .group(PORT_CHIP)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .px(rems_from_px(4.))
                    .rounded(rems_from_px(4.))
                    .text_color(if lit { chrome.focus } else { chrome.secondary })
                    .when(forwarding == Some(Forwarding::Opening), |chip| chip.opacity(0.6))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                    .child(SharedString::from(number))
                    .child(port_glyph(id, port, stoppable, cx))
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        // The browser, not the session: the row stays as
                        // it is.
                        cx.stop_propagation();
                        shell::later(cx, move |shell, cx| shell.open_port(host, port, cx));
                    }))
                    .into_any_element()
            })
            .collect()
    }

    /// What the row offers under the pointer, laid over its end (D425):
    /// the arrow that brings a session open in another window here, and
    /// the cross that stops it.
    fn row_actions(&self, id: Key, tag: &str, away: Away, cx: &Context<Self>) -> Vec<AnyElement> {
        // Pulled from the window that wants it (P16 in the archive): the
        // session in another window comes here, into the active group.
        let here = self.window;
        let bring = away.other.map(|_| {
            let selector = format!("bring-{tag}");
            div().flex_none().debug_selector(move || selector.clone()).child(
                Button::new(SharedString::from(format!("bring-{tag}")))
                    .icon(IconName::ArrowLeft)
                    .ghost()
                    .xsmall()
                    .accessibility_label(t!("session-bring-here"))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        shell::later(cx, move |shell, cx| shell.show_at(id, molf_layout::Place::Window(here), cx));
                        this.keyboard_to_terminal(cx);
                    })),
            )
        });
        // A cross at the end of the row, as on a tab. It carries no tooltip
        // of its own: the row's tooltip is already showing there, and two at
        // once cover each other.
        let selector = format!("stop-{tag}");
        let stop = div().flex_none().debug_selector(move || selector.clone()).child(
            Button::new(SharedString::from(format!("stop-{tag}")))
                .icon(IconName::Close)
                .ghost()
                .xsmall()
                .accessibility_label(t!("session-stop"))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.stop(id, window, cx);
                })),
        );
        bring.map(IntoElement::into_any_element).into_iter().chain(std::iter::once(stop.into_any_element())).collect()
    }
}

/// The arrow beside a port's number and, over it while the pointer is on
/// the chip, the × that stops the server (D430): one box of the arrow's
/// size either way, so nothing moves as the pointer comes or goes. The ×
/// is a click of its own, past the chip's and the row's. Without
/// `stoppable` there is only the arrow.
fn port_glyph(id: Key, port: u16, stoppable: bool, cx: &Context<SessionList>) -> AnyElement {
    let size = rems_from_px(PORT_GLYPH);
    let arrow = div()
        .size_full()
        .when(stoppable, |arrow| arrow.group_hover(PORT_CHIP, |s| s.invisible()))
        .child(Icon::default().path(OPEN).size(size));
    let stop = stoppable.then(|| {
        let selector = format!("port-stop-{}-{port}", tag(id));
        let label = t!("port-stop", port = port.to_string());
        let tooltip: SharedString = label.clone().into();
        let danger = cx.theme().danger;
        // Hidden it is neither drawn nor pressed: it comes with the chip's
        // hover, as a row's buttons come with the row's.
        div().absolute().top_0().left_0().size_full().invisible().group_hover(PORT_CHIP, |s| s.visible()).child(
            control_with_id(SharedString::from(selector.clone()), Role::Button, label)
                .debug_selector(move || selector.clone())
                .size_full()
                .cursor_pointer()
                .hover(move |s| s.text_color(danger))
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                .child(Icon::new(IconName::Close).size(size))
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    // The server: not the browser, not the row.
                    cx.stop_propagation();
                    shell::later(cx, move |shell, cx| shell.stop_port(id, port, cx));
                })),
        )
    });
    let selector = format!("port-glyph-{}-{port}", tag(id));
    div()
        .debug_selector(move || selector.clone())
        .relative()
        .flex_none()
        .size(size)
        .child(arrow)
        .children(stop)
        .into_any_element()
}

/// The row's menu. Its commands act on the cursor, which the right click
/// put on this row; moving and bringing name the session itself.
/// No Pin: the list is folders, not a pinned part and the rest (D290).
fn row_menu(menu: PopupMenu, id: Key, here: molf_layout::WindowId, foreign: bool, cx: &App) -> PopupMenu {
    let mut menu = menu
        .item(PopupMenuItem::new(t!("session-rename")).action(Box::new(Rename)))
        .item(PopupMenuItem::new(t!("session-reset-name")).action(Box::new(ResetName)))
        .separator();
    if foreign {
        menu = menu.item(PopupMenuItem::new(t!("session-bring-here")).on_click(move |_, _, cx| {
            shell::later(cx, move |shell, cx| shell.show_at(id, molf_layout::Place::Window(here), cx))
        }));
    }
    // Every other window but this one and the one the session is in, as
    // they are when the menu opens.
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
        menu = menu.item(PopupMenuItem::new(t!("move-to-window", n = number)).on_click(move |_, _, cx| {
            shell::later(cx, move |shell, cx| shell.show_at(id, molf_layout::Place::Window(target), cx))
        }));
    }
    menu = menu.item(PopupMenuItem::new(t!("session-open-in-new-window")).action(Box::new(OpenInNewWindow)));
    // Its ports forwarded here, each to let go of (D331).
    let forwarded: Vec<u16> = {
        let shell = shell::shell(cx);
        let shell = shell.read(cx);
        let ports = shell.session(id).map(|info| info.ports().to_vec()).unwrap_or_default();
        ports.into_iter().filter(|port| shell.forwarding(id.host, *port).is_some()).collect()
    };
    if !forwarded.is_empty() {
        menu = menu.separator();
    }
    for port in forwarded {
        menu = menu.item(
            PopupMenuItem::new(t!("port-stop-forwarding", port = port.to_string()))
                .on_click(move |_, _, cx| shell::later(cx, move |shell, cx| shell.stop_forward(id.host, port, cx))),
        );
    }
    menu.separator().item(PopupMenuItem::new(t!("session-stop")).action(Box::new(Stop)))
}
