//! One row of the list (S1): a session's name and folder, its agent's dot,
//! where it is open, and what a click, a drag and a right click do to it.

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, Theme,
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

use super::{SessionList, Slot, agent_dot};
use crate::gui::scale::rems_from_px;
use crate::gui::{
    control::control_with_id,
    shell::{self, Dragged, Shell},
    table::{Key, LOCAL},
};
use crate::t;

/// What a dragged row shows under the cursor.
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

/// A session as its section lays it out.
pub(super) struct Row<'a> {
    pub key: Key,
    /// Its place in the person's order.
    pub index: usize,
    /// One past the last index of its section: a drop after the section's
    /// last row draws its line under it.
    pub section_end: usize,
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
        let Row { key: id, index, section_end, info, place } = row;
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
        let dot = agent_dot(info, theme);
        // Where dictated text will go (V5), as on its tab: in the agent's
        // place for the few seconds it lasts.
        let dictating = shell
            .dictation()
            .filter(|dictation| dictation.target.session == id)
            .map(|dictation| crate::gui::voice::target_dot(dictation, cx));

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
            .child(self.row_text(id, info, &cwd, away, shell, cx))
            .children(self.row_ends(id, &tag, away_from_here, cx))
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
                let (here, pinned) = (self.window, info.pinned);
                move |menu, _, cx| row_menu(menu, id, here, pinned, foreign, cx)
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

    /// Two lines: the name — or the field renaming it — and under it the
    /// folder (S1), after the host's name when it is another one (D211).
    fn row_text(
        &self,
        id: Key,
        info: &SessionInfo,
        cwd: &str,
        away: bool,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let name: AnyElement = match self.editing.as_ref().filter(|e| e.session == id) {
            Some(editing) => Input::new(&editing.input).xsmall().appearance(false).into_any_element(),
            None => div()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(SharedString::from(info.name.clone()))
                .into_any_element(),
        };
        let place = shell.far_name(id.host);
        let under: SharedString = if away { t!("session-offline").into() } else { cwd.to_string().into() };
        v_flex().flex_1().min_w_0().gap(px(1.)).child(name).child(
            gpui_kit::component::h_flex()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .overflow_hidden()
                .whitespace_nowrap()
                .children(
                    place.map(|place| div().flex_none().text_color(theme.foreground).child(SharedString::from(place))),
                )
                .child(div().min_w_0().overflow_hidden().text_ellipsis().child(under)),
        )
    }

    /// The row's end: where the session is when not here, the arrow that
    /// brings it here, and the cross that stops it.
    fn row_ends(&self, id: Key, tag: &str, away: Away, cx: &Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        // Where the session is when it is not here: another window, or none.
        let where_label: Option<SharedString> = match (away.other, away.hidden) {
            (Some(number), _) => Some(t!("session-in-window", n = number).into()),
            (None, true) => Some(t!("session-not-open").into()),
            _ => None,
        };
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
                    .invisible()
                    .group_hover("row", |s| s.visible())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        shell::later(cx, move |shell, cx| shell.show_at(id, molf_layout::Place::Window(here), cx));
                        this.keyboard_to_terminal(cx);
                    })),
            )
        });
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
        // Lines changed in its repository, while a Changes panel is open (D300).
        crate::gui::changes::badge(id, cx)
            .into_iter()
            .chain(where_label.map(|label| {
                div().flex_none().text_xs().text_color(theme.muted_foreground).child(label).into_any_element()
            }))
            .chain(bring.map(IntoElement::into_any_element))
            .chain(std::iter::once(stop.into_any_element()))
            .collect()
    }
}

/// The row's menu. Its commands act on the cursor, which the right click
/// put on this row; moving and bringing name the session itself.
fn row_menu(menu: PopupMenu, id: Key, here: molf_layout::WindowId, pinned: bool, foreign: bool, cx: &App) -> PopupMenu {
    let pin_label = if pinned { t!("session-unpin") } else { t!("session-pin") };
    let mut menu = menu
        .item(PopupMenuItem::new(pin_label).action(Box::new(TogglePin)))
        .separator()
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
    menu.item(PopupMenuItem::new(t!("session-open-in-new-window")).action(Box::new(OpenInNewWindow)))
        .separator()
        .item(PopupMenuItem::new(t!("session-stop")).action(Box::new(Stop)))
}
