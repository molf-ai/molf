//! One tab in a group's strip: its label, the agent's state beside it, its
//! menu.

use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, menu::ContextMenuExt as _, tooltip::Tooltip};
use gpui_kit::{AnyElement, Context, Role, SharedString, Window, div, prelude::*};
use molf_layout::{Content, GroupId, Place};

use super::{Frame, Targets, WindowView};
use crate::gui::look;
use crate::gui::scale::rems_from_px;
use crate::gui::{
    control::control_with_id,
    shell::{self, Dragged, Shell},
    voice,
};
use crate::t;

/// How much faster a tab's name gives way than what stands beside it: a
/// long name shrinks to its floor (`look::name_floor`) before the badge
/// beside it loses a character, and a short one keeps its floor while the
/// badge is cut.
const NAME_SHRINKS: f32 = 1000.;

/// What a dragged tab shows under the cursor.
pub(super) struct DragGhost(pub(super) SharedString);

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chrome = look::Chrome::of(cx.theme());
        div()
            .px(rems_from_px(10.))
            .py(rems_from_px(5.))
            .rounded(rems_from_px(look::TAB_RADIUS))
            .bg(chrome.raised)
            .text_color(chrome.text)
            .text_size(rems_from_px(look::TEXT_BODY))
            .child(self.0.clone())
    }
}

/// What every tab of one strip shares.
pub(super) struct Strip<'a> {
    pub group: GroupId,
    /// The index of the group's selected tab.
    pub selected: usize,
    /// The group is the window's active one: its selected tab is the one
    /// the keyboard is in.
    pub active: bool,
    pub shell: &'a Shell,
    pub targets: &'a Targets,
    pub frame: &'a Frame,
}

impl WindowView {
    /// The `i`-th tab of `strip`: flat, a pill of the raised colour when it
    /// is the one shown (D289).
    pub(super) fn tab(&self, strip: &Strip, i: usize, tab: &molf_layout::Tab, cx: &Context<Self>) -> AnyElement {
        let Strip { group, active, shell, targets, frame, .. } = *strip;
        let selected = strip.selected == i;
        let chrome = frame.chrome;
        let tab_id = tab.id;
        let key = tab.session();
        let session = key.and_then(|s| shell.session(s));
        let label: SharedString = match tab.content {
            Content::SessionList => t!("sessions-title").into(),
            Content::Session(_) => session.map(|s| s.name.clone()).unwrap_or_default().into(),
        };
        // The agent's state on the tab as in the list (W4, S8).
        let glyph = session.map(|s| look::AgentLook::of(s).glyph(&chrome, 12., format!("tab-glyph-{}", tab_id.0)));
        // Where dictated text will go (V5): in the agent's place for the
        // few seconds it lasts.
        let dictating = shell
            .dictation()
            .filter(|dictation| key.is_some_and(|k| k == dictation.target.session))
            .map(|dictation| voice::target_dot(dictation, cx));
        let bell = key.is_some_and(|k| shell.bell(k));
        // A tab whose close only hides it — a pinned session's, the list's,
        // one on a host out of reach (D115) — says so: a dash, not a
        // cross.
        let hides = shell.closing_hides(tab_id);
        let (close_icon, close_label) =
            if hides { (IconName::Minus, t!("tab-hide")) } else { (IconName::Close, t!("tab-close")) };
        let ghost = label.clone();
        let targets = targets.clone();
        let hover = chrome.hover();
        // Where the keyboard is, when there is more than one group to be in:
        // a ring of the focus colour (D289).
        let ring = selected && active && frame.split;
        control_with_id(("tab", tab_id.0), Role::Tab, label.clone())
            .debug_selector(move || format!("tab-{}", tab_id.0))
            .when_some(session.and_then(look::background_status), |tab, status| {
                tab.tooltip(move |window, cx| Tooltip::new(status.clone()).build(window, cx))
            })
            .flex_none()
            .max_w(rems_from_px(220.))
            .h(rems_from_px(look::TAB_HEIGHT))
            .pl(rems_from_px(10.))
            .pr(rems_from_px(4.))
            .flex()
            .items_center()
            .gap(rems_from_px(7.))
            .text_size(rems_from_px(look::TEXT_BODY))
            .rounded(rems_from_px(look::TAB_RADIUS))
            .border_1()
            .border_color(if ring { chrome.focus_ring() } else { gpui_kit::transparent_black() })
            .text_color(if selected { chrome.text } else { chrome.secondary })
            .when(selected, |d| d.bg(if active { chrome.raised } else { hover }))
            .when(!selected, |d| d.hover(move |s| s.bg(hover)))
            .map(|tab| match dictating {
                Some(dictating) => tab.child(dictating),
                None => tab.children(glyph),
            })
            .child({
                // The name gives way first, down to its floor; then what
                // stands beside it is cut (`changes::badge`).
                let mut name = div()
                    .debug_selector(move || format!("tab-name-{}", tab_id.0))
                    .min_w(look::name_floor(&label))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(label);
                name.style().flex_shrink = Some(NAME_SHRINKS);
                name
            })
            // Lines changed in its repository, while a Changes panel is open (D300).
            .children(key.and_then(|k| crate::gui::changes::badge(k, cx)))
            // With more than one host in the window each tab says whose it
            // is, after its name: two sessions of one name on two machines
            // are told apart (D211). Quietly: muted text, nothing round it.
            // Cut, as the badge is, before the name goes below its floor or
            // the close button out of the tab: a Mac's own name is long.
            .children(key.filter(|_| frame.hosts).map(|k| {
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(rems_from_px(look::TEXT_SMALL))
                    .text_color(chrome.muted)
                    .child(SharedString::from(shell.host_name(k.host)))
            }))
            .when(bell, |d| d.child(div().flex_none().size(rems_from_px(6.)).rounded_full().bg(chrome.needs_you)))
            .child(
                control_with_id(("close", tab_id.0), Role::Button, close_label.clone())
                    .debug_selector(move || format!("close-{}", tab_id.0))
                    .flex_none()
                    .p(rems_from_px(3.))
                    .rounded(rems_from_px(look::HOVER_RADIUS))
                    .text_color(chrome.muted)
                    .hover(move |s| s.bg(hover).text_color(chrome.text))
                    .child(gpui_kit::component::Icon::new(close_icon).xsmall())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.act(cx, move |shell, _, cx| shell.close_tab(tab_id, cx));
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.with_model(cx, move |ws, _| drop(ws.select(tab_id)))))
            .on_drag(Dragged::Tab(tab_id), move |drag, _, _, cx| {
                // Kept where a release outside every window can find
                // it; this window is mid-update here, so the view
                // itself hears of the drag from its root (W6).
                let drag = *drag;
                shell::shell(cx).update(cx, |shell, _| shell.begin_drag(drag));
                let ghost = ghost.clone();
                cx.new(|_| DragGhost(ghost))
            })
            .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                cx.stop_propagation();
                this.drop_on_strip(group, i, false, drag, window, cx)
            }))
            .context_menu(move |menu, _, _| {
                use gpui_kit::component::menu::PopupMenuItem;
                // No Pin here: the list is folders, not a pinned part and
                // the rest (D290).
                let mut menu = menu;
                for (number, target) in targets.iter().copied() {
                    menu = menu.item(PopupMenuItem::new(t!("move-to-window", n = number)).on_click(move |_, _, cx| {
                        shell::later(cx, move |shell, cx| {
                            drop(shell.apply(cx, |ws| ws.move_tab(tab_id, Place::Window(target))))
                        })
                    }));
                }
                menu.item(
                    PopupMenuItem::new(close_label.clone())
                        .on_click(move |_, _, cx| shell::later(cx, move |shell, cx| shell.close_tab(tab_id, cx))),
                )
            })
            .into_any_element()
    }
}
