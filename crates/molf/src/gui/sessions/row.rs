//! One row of the list (S1): a session's name, its agent's state, its
//! ports and how long it has been as it is, and what a click, a drag and a
//! right click do to it. One line, laid out as a past conversation's under
//! its project (D433); its folder, its host, where it is open and what its
//! agent last said are in its tooltip.

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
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
    ports::{Forwarding, chip_label},
    shell::{self, Dragged, Shell},
    table::{Key, LOCAL},
};
use crate::t;

/// How many of a session's ports its row shows: a dev server and its
/// helpers fit, a session listening on a dozen is not drawn as a dozen.
const SHOWN_PORTS: usize = 3;

/// The mark beside a port: Lucide's `arrow-up-right`, "opens elsewhere".
const OPEN: &str = "icons/arrow-up-right.svg";

/// The size of that mark, and of the × that takes its place (D432).
const PORT_GLYPH: f32 = 10.;

/// The group a port's chip is to its × (D432): every chip names it, and
/// GPUI asks the innermost one being drawn.
const PORT_CHIP: &str = "port-chip";

/// The slot the state's glyph stands in — the dictation dot takes it for
/// the seconds it lasts (V5) — wider than the glyph, so neither moves the
/// name; centred on the column of a conversation's icon (D433).
const SLOT: f32 = 16.;
/// From the slot to the name: the name starts where a conversation's
/// title does.
const SLOT_GAP: f32 = look::LINE_GAP - (SLOT - look::LINE_ICON) / 2.;
/// The pixel of border every row keeps for the keyboard's ring.
const RING: f32 = 1.;
/// Between the end of the row's line and its edge.
const PAD: f32 = 4.;
/// The line's ports, as high as the line inside the ring: a port that has
/// no room wraps onto a second line below it, out of sight.
const PORTS_HEIGHT: f32 = look::ROW_HEIGHT - 2. * RING;

/// How much of an agent's last reply a row's tooltip shows (D433). The
/// daemon sends at most the first 140 characters of its first line (D423),
/// two or three lines at the tooltip's width; this cap, and the five lines,
/// guard against a daemon that sends more.
const REPLY_CHARS: usize = 240;
const REPLY_LINES: usize = 5;
/// A tooltip with a reply in it is this wide, and none is wider: GPUI lays
/// a tooltip out at its least width, which would wrap a reply after every
/// word.
const TIP_WIDTH: f32 = 300.;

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

/// What a row's tooltip says (D433): what its one line has no room for.
/// The second line it replaced said the folder's tail, the host, where the
/// session is and "offline"; the tooltip has room for the whole folder and
/// for what the agent last said.
#[derive(Clone, Debug, PartialEq)]
struct RowTip {
    /// The folder, from `~`.
    folder: String,
    status: Option<String>,
    /// The host when it is another one, where the session is when it is not
    /// here, "offline" while its host is away: one line.
    facts: Vec<String>,
    /// The terminal's title, when it says something the folder and the
    /// name do not (S1, S4).
    title: Option<String>,
    /// The start of the agent's last reply (D423).
    reply: Option<String>,
}

impl RowTip {
    /// `folder` is the session's folder as its host has it from `~`;
    /// `host`, its host's name when that is not this machine.
    fn new(info: &SessionInfo, folder: String, host: Option<String>, place: Away, away: bool) -> Self {
        let mut facts: Vec<String> = host.into_iter().collect();
        match (place.other, place.hidden) {
            (Some(number), _) => facts.push(t!("session-in-window", n = number)),
            (None, true) => facts.push(t!("session-not-open")),
            (None, false) => {}
        }
        if away {
            facts.push(t!("session-offline"));
        }
        // A shell's title is often its folder again, and an agent's its
        // name with the agent's mark before it (S4): those say nothing new.
        // One that merely holds the name — "cargo build" beside a session
        // named "build" — does.
        let bare = info.title.trim().trim_start_matches(|c: char| !c.is_alphanumeric()).trim();
        let title = Some(info.title.trim())
            .filter(|title| !title.is_empty() && *title != folder && *title != info.name && bare != info.name)
            .map(String::from);
        let reply = info.last_reply.as_deref().and_then(excerpt);
        Self { folder, status: look::background_status(info), facts, title, reply }
    }

    /// The tooltip's content, in the library's tooltip; `tag` names its
    /// parts for the tests.
    fn view(&self, tag: &str, cx: &App) -> AnyElement {
        let chrome = look::Chrome::of(cx.theme());
        let selector = |part: &str| {
            let selector = format!("session-tip-{part}-{tag}");
            move || selector
        };
        v_flex()
            .debug_selector(selector("card"))
            .max_w(rems_from_px(TIP_WIDTH))
            .when(self.reply.is_some(), |tip| tip.min_w(rems_from_px(TIP_WIDTH)))
            .gap(rems_from_px(2.))
            .child(
                div()
                    .debug_selector(selector("folder"))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    // A folder's end is what tells two checkouts apart.
                    .text_ellipsis_start()
                    .child(SharedString::from(self.folder.clone())),
            )
            .when_some(self.status.clone(), |tip, status| {
                tip.child(div().debug_selector(selector("status")).child(SharedString::from(status)))
            })
            .when(!self.facts.is_empty(), |tip| {
                tip.child(
                    div()
                        .debug_selector(selector("facts"))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        // A tailnet's host name can be longer than the card.
                        .text_ellipsis()
                        .child(SharedString::from(self.facts.join(" · "))),
                )
            })
            .when_some(self.title.clone(), |tip, title| {
                tip.child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(SharedString::from(title)))
            })
            .when_some(self.reply.clone(), |tip, reply| {
                tip.child(
                    div()
                        .debug_selector(selector("reply"))
                        .text_color(chrome.secondary)
                        .line_clamp(REPLY_LINES)
                        .text_ellipsis()
                        .child(SharedString::from(reply)),
                )
            })
            .into_any_element()
    }
}

/// An agent's last reply as a tooltip shows it: its words on one line,
/// cut after [`REPLY_CHARS`] characters. `None` for nothing to say.
fn excerpt(reply: &str) -> Option<String> {
    let words = reply.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.is_empty() {
        return None;
    }
    Some(match words.char_indices().nth(REPLY_CHARS) {
        Some((at, _)) => format!("{}…", words[..at].trim_end()),
        None => words,
    })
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
        // Away: the rows stay where they were, faded, and the tooltip says
        // so; the terminal says it once more with what to do (D211).
        let away = !shell.connected_to(id.host);
        let folder = info.cwd.display_from(shell.home_of(id.host));
        let tip = RowTip::new(info, folder, shell.far_name(id.host), away_from_here, away);
        let chrome = look::Chrome::of(theme);
        let state = AgentLook::of(info);
        let glyph = state.glyph(&chrome, look::LINE_ICON, format!("row-glyph-{tag}"));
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
        // narrow row from the name. The line keeps its ports clear of them.
        let buttons = self.row_actions(id, &tag, away_from_here, cx);
        let covered = look::hover_actions_width(buttons.len());
        let actions = look::hover_actions(self.hovered_fill(fill, shell, &chrome), buttons)
            .invisible()
            .group_hover("row", |s| s.visible());
        let list = cx.entity().downgrade();
        let held = list.clone();
        let selector = format!("session-{tag}");
        let (slot, dimmed, tip_tag) = (format!("session-glyph-{tag}"), format!("session-dimmed-{tag}"), tag.clone());
        let row = control_with_id(SharedString::from(selector.clone()), Role::ListItem, label.clone())
            .debug_selector(move || selector.clone())
            .group("row")
            .relative()
            .h(rems_from_px(look::ROW_HEIGHT))
            .pl(rems_from_px(look::LINE_INSET - (SLOT - look::LINE_ICON) / 2. - RING))
            .pr(rems_from_px(PAD))
            .flex()
            .items_center()
            .rounded(rems_from_px(look::ROW_RADIUS))
            // Kept even unmarked, so the keyboard's ring moves nothing.
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .text_size(rems_from_px(look::TEXT_SMALL))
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
            .tooltip(move |window, cx| match super::tooltips_held(&held, cx) {
                true => super::nothing(cx),
                false => {
                    let (tip, tag) = (tip.clone(), tip_tag.clone());
                    Tooltip::element(move |_, cx| tip.view(&tag, cx)).build(window, cx)
                }
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(rems_from_px(SLOT_GAP))
                    // Open elsewhere or nowhere: dimmed, not gone (S1, W3,
                    // P15 in the archive). Every window has the same list;
                    // its own sessions stand out in it. What the row says
                    // is dimmed, not the row: its fill under the pointer is
                    // every item's (D350).
                    .when(foreign && !away, |s| look::dimmed(s, dimmed))
                    .when(away, |s| s.opacity(look::AWAY))
                    .child(
                        div()
                            .debug_selector(move || slot)
                            .w(rems_from_px(SLOT))
                            .flex_none()
                            .flex()
                            .justify_center()
                            .map(|slot| match dictating {
                                Some(dictating) => slot.child(dictating),
                                None => slot.child(glyph),
                            }),
                    )
                    .child(self.row_text(id, info, covered, shell, cx))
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

    /// The one line (D433): the name — or the field renaming it — then the
    /// ports the session listens on, then how long its agent has been as it
    /// is; an agent waiting for the person says that instead, in the colour
    /// of it. The name gives way first, down to its floor (D333, D425),
    /// then the ports, whole; what stands at the end never does. Where the
    /// session is, its folder and its host went to the tooltip with the
    /// second line (D289): it cut a narrow row's name to three letters.
    /// `covered` is how much of the row's end its buttons cover under the
    /// pointer.
    fn row_text(
        &self,
        id: Key,
        info: &SessionInfo,
        covered: f32,
        shell: &Shell,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let chrome = look::Chrome::of(cx.theme());
        let tag = tag(id);
        let away = !shell.connected_to(id.host);
        let name_floor = look::name_floor(&info.name);
        let name: AnyElement = match self.editing.as_ref().filter(|e| e.session() == Some(id)) {
            // The library's smallest field is 20 px high: it fits the line.
            Some(editing) => div()
                .debug_selector({
                    let selector = format!("session-rename-{tag}");
                    move || selector
                })
                .flex_1()
                .min_w(name_floor)
                .child(Input::new(&editing.input).xsmall().appearance(false))
                .into_any_element(),
            None => {
                let selector = format!("session-name-{tag}");
                div()
                    .debug_selector(move || selector.clone())
                    .flex_1()
                    .min_w(name_floor)
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(SharedString::from(info.name.clone()))
                    .into_any_element()
            }
        };
        // Waiting for the person is said where the age would be: the glyph
        // says it too, in a shape, and the word in its colour is what the
        // eye finds (D289). A host away has nothing current to say.
        let end = match (away, AgentLook::of(info)) {
            (false, AgentLook::NeedsYou) => {
                Some((t!("agent-state-needs-you"), chrome.needs_you, format!("session-needs-you-{tag}")))
            }
            _ => shell.since(id).map(|at| (look::ago(at.elapsed()), chrome.muted, format!("session-age-{tag}"))),
        };
        let ports = if away { Vec::new() } else { self.port_chips(id, info, shell, cx) };
        // Under the pointer the row's buttons lie over the end of this line
        // (D425). The age is narrower than they are, and a port takes a
        // click of its own: under Bring here, a click on a port's arrow
        // brought the session. With ports on the line, its end keeps clear
        // what the buttons cover, less the row's pad and the gap before it.
        let room = if ports.is_empty() { 0. } else { covered - PAD - look::NAME_GAP };
        // The line keeps the name's floor beside what stands at its end, and
        // the gap before the ports: the ports go to nothing, their gap
        // stays.
        let mut floor = look::name_floor_beside(&info.name, end.as_ref().map(|(text, ..)| text.as_str()));
        if !ports.is_empty() {
            let kept = name_floor + rems_from_px(look::NAME_GAP + room);
            if kept.0 > floor.0 {
                floor = kept;
            }
            floor += rems_from_px(look::NAME_GAP);
        }
        let end = end.map(|(text, color, selector)| {
            div().debug_selector(move || selector).flex_none().text_color(color).child(SharedString::from(text))
        });
        let end = (end.is_some() || room > 0.)
            .then(|| h_flex().flex_none().justify_end().min_w(rems_from_px(room)).children(end));
        // A port is shown whole or not at all: one cut through its number,
        // "5173" as "51", reads as another port. One that has no room wraps
        // onto a line below, out of sight. The empty first item lets the
        // first port wrap too, as a line takes its first item whatever its
        // width; it is as high as the line, or its line would take no
        // height and the next one would be in sight.
        let ports = (!ports.is_empty()).then(|| {
            let selector = format!("session-ports-{tag}");
            h_flex()
                .debug_selector(move || selector)
                .min_w_0()
                .h(rems_from_px(PORTS_HEIGHT))
                .flex_wrap()
                .content_start()
                .overflow_hidden()
                .child(div().h(rems_from_px(PORTS_HEIGHT)))
                .children(ports.into_iter().enumerate().map(|(at, chip)| {
                    h_flex()
                        .flex_none()
                        .h(rems_from_px(PORTS_HEIGHT))
                        .when(at > 0, |cell| cell.pl(rems_from_px(2.)))
                        .child(chip)
                }))
        });
        h_flex()
            .flex_1()
            // What stands after the line — a badge of changed lines — is
            // cut before the name goes below its floor.
            .min_w(floor)
            .gap(rems_from_px(look::NAME_GAP))
            .child(name)
            .children(ports)
            .children(end)
    }

    /// The ports the session listens on (D330), lowest first, a few of
    /// them: each a click away from the browser — another host's forwarded
    /// as it appears (D447), or by the click (D331). A forwarded one is in
    /// the focus colour, its tooltip naming the port here when that is
    /// another; "Stop forwarding" is in the row's menu. Under the pointer
    /// the arrow gives its place to a × that stops the server (D432).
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
                let label = chip_label(here, port, forwarding);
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
/// the chip, the × that stops the server (D432): one box of the arrow's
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

#[cfg(test)]
mod tests {
    use super::*;

    fn info(title: &str, reply: Option<&str>) -> SessionInfo {
        SessionInfo {
            id: molf_proto::SessionId(1),
            incarnation: 1,
            name: "Fix the tests".into(),
            user_name: None,
            cwd: molf_proto::WirePath::new("/home/me/src/flof"),
            title: title.into(),
            cols: 80,
            rows: 24,
            lifecycle: molf_proto::Lifecycle::Running,
            agent: None,
            pinned: false,
            repo: None,
            ports: None,
            port_details: None,
            queued: Vec::new(),
            last_reply: reply.map(String::from),
        }
    }

    #[test]
    fn the_tooltip_names_background_shells_only_while_the_prompt_is_ready() {
        let mut session = info("", None);
        session.agent = Some(molf_proto::AgentInfo {
            name: "claude".into(),
            state: molf_proto::AgentState::Present,
            background: 1,
            what: None,
            seen: true,
        });
        let tip = |info: &SessionInfo| RowTip::new(info, "/srv".into(), None, HERE, false);
        assert_eq!(tip(&session).status.as_deref(), Some("Done · 1 background shell running"));
        session.agent.as_mut().unwrap().background = 0;
        assert_eq!(tip(&session).status, None);
        session.agent.as_mut().unwrap().background = 2;
        session.agent.as_mut().unwrap().state = molf_proto::AgentState::Working;
        assert_eq!(tip(&session).status, None);
    }

    const HERE: Away = Away { hidden: false, other: None };

    /// D433: what the second line said is in the tooltip — the whole
    /// folder, the host, where the session is, "offline" — and with it the
    /// start of what the agent last said, on one line, cut short.
    #[test]
    fn the_tooltip_says_what_the_line_has_no_room_for() {
        let reply = format!("All  green.\n\n{}", "word ".repeat(80));
        let tip = RowTip::new(
            &info("", Some(&reply)),
            "~/src/flof".into(),
            Some("opolelink".into()),
            Away { hidden: false, other: Some(2) },
            true,
        );
        assert_eq!(tip.folder, "~/src/flof");
        assert_eq!(tip.facts, ["opolelink".to_string(), t!("session-in-window", n = 2), t!("session-offline")]);
        let said = tip.reply.expect("the last reply");
        assert!(said.starts_with("All green. word word"), "{said}");
        assert!(said.ends_with('…') && said.chars().count() <= REPLY_CHARS + 1, "{said}");

        let hidden = RowTip::new(&info("", None), "/srv".into(), None, Away { hidden: true, other: None }, false);
        assert_eq!(hidden.facts, [t!("session-not-open")]);
        assert_eq!(hidden.reply, None);
        let here = RowTip::new(&info("", Some(" \n ")), "/srv".into(), None, HERE, false);
        assert!(here.facts.is_empty() && here.reply.is_none(), "{here:?}");
    }

    /// S1, S4: the terminal's title, only when it says something the folder
    /// and the name do not.
    #[test]
    fn the_tooltip_keeps_a_title_that_says_something_else() {
        let tip = |title: &str| RowTip::new(&info(title, None), "~/src/flof".into(), None, HERE, false).title;
        assert_eq!(tip("vim notes.md"), Some("vim notes.md".into()));
        assert_eq!(tip("~/src/flof"), None, "the folder again");
        assert_eq!(tip("✳ Fix the tests"), None, "the name again");
        assert_eq!(tip("Fix the tests"), None);
        assert_eq!(tip(""), None);
        let named = |name: &str, title: &str| {
            let mut session = info(title, None);
            session.name = name.into();
            RowTip::new(&session, "~/src/flof".into(), None, HERE, false).title
        };
        assert_eq!(named("build", "cargo build"), Some("cargo build".into()), "the name in it, and more");
        assert_eq!(named("flof", "vim ~/src/flof/x.rs"), Some("vim ~/src/flof/x.rs".into()));
        assert_eq!(named("", "vim notes.md"), Some("vim notes.md".into()), "no name hides nothing");
    }

    #[test]
    fn a_reply_is_one_line_and_cut_short() {
        assert_eq!(excerpt("Done."), Some("Done.".into()));
        assert_eq!(excerpt("  a\tb \n c "), Some("a b c".into()));
        assert_eq!(excerpt(""), None);
        let long = "я".repeat(REPLY_CHARS + 10);
        let cut = excerpt(&long).unwrap();
        assert_eq!(cut.chars().count(), REPLY_CHARS + 1, "the characters and the ellipsis");
    }
}
