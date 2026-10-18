//! The sidebar (D289): the session list's group when it stands alone at an
//! edge of the window, drawn straight on the window's material — no card,
//! no edge. At its top the macOS buttons, the list's own handle (it still
//! moves like a tab, W10) and the window's leading items; under them the
//! way into the palette; at its foot a place for what goes there.

use gpui_kit::component::{ActiveTheme as _, Icon, IconName};
use gpui_kit::{AnyElement, Context, FontWeight, Role, SharedString, div, prelude::*, px};
use molf_keymap::actions::workspace as ws_actions;
use molf_layout::Group;

use super::{Frame, WindowView, tab::DragGhost};
use crate::gui::look;
use crate::gui::scale::rems_from_px;
use crate::gui::{
    control::control_with_id,
    shell::{self, Dragged, Shell},
};
use crate::t;

impl WindowView {
    /// `lights`: the macOS buttons stand at its top, as it is at the left.
    pub(super) fn sidebar(
        &self,
        group: &Group,
        lights: bool,
        shell: &Shell,
        frame: &Frame,
        cx: &Context<Self>,
    ) -> AnyElement {
        let gid = group.id;
        let chrome = frame.chrome;
        let tab_count = group.tabs().len();
        let pad = rems_from_px(look::SIDEBAR_PAD);
        // The top row lines up with the island's tab bar; it is the strip of
        // the list's group, so a tab let go on it joins the group.
        let top = div()
            .id(("strip", gid.0))
            .debug_selector(move || format!("strip-{}", gid.0))
            .flex_none()
            .h(rems_from_px(look::ISLAND_INSET + 1. + look::TAB_BAR_HEIGHT))
            .pt(rems_from_px(look::ISLAND_INSET + 1.))
            .px(pad)
            .flex()
            .flex_row()
            .items_center()
            .gap(rems_from_px(4.))
            .drag_over::<Dragged>(move |style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, drag: &Dragged, window, cx| {
                this.drop_on_strip(gid, tab_count, false, drag, window, cx)
            }))
            .when(lights, |row| {
                // From the sidebar's left edge to the end of the buttons' room.
                let room = look::TRAFFIC_LIGHTS_SPACE - look::SIDEBAR_PAD;
                row.child(self.grip(("grip-lights", gid.0), div().flex_none().w(px(room)).h_full()))
            })
            .children(group.tabs().first().map(|tab| self.list_handle(tab.id, frame, cx)))
            .child(self.grip(("grip-sidebar", gid.0), div().flex_1().min_w(rems_from_px(8.)).h_full()))
            .children(self.lead(shell, true, cx));
        let hint = frame.palette_key.clone();
        let search = div()
            .id("sidebar-search")
            .debug_selector(|| "sidebar-search".into())
            .flex_none()
            .mx(pad)
            .mb(rems_from_px(8.))
            .h(rems_from_px(look::SEARCH_HEIGHT))
            .px(rems_from_px(12.))
            .flex()
            .items_center()
            .gap(rems_from_px(8.))
            .rounded_full()
            .bg(chrome.raised)
            .text_size(rems_from_px(look::TEXT_BODY))
            .text_color(chrome.muted)
            .cursor_pointer()
            .child(Icon::new(IconName::Search).size(rems_from_px(14.)).text_color(chrome.muted))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(t!("sidebar-search")))
            .children(hint.map(|hint| div().flex_none().text_size(rems_from_px(look::TEXT_SMALL)).child(hint)))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ws_actions::CommandPalette), cx));
        let list = self
            .group_body(gid, true, div().size_full().child(self.list.clone()).into_any_element(), cx)
            .px(rems_from_px(look::SIDEBAR_PAD - 4.));
        div()
            .debug_selector(|| "sidebar".into())
            .size_full()
            .flex()
            .flex_col()
            .child(top)
            .child(search)
            .child(list)
            .children(self.sidebar_foot(shell, cx))
            .into_any_element()
    }

    /// The list's tab, as the sidebar shows it: a quiet title the list is
    /// dragged by, as any tab is (W10), and a click into the list.
    fn list_handle(&self, tab_id: molf_layout::TabId, frame: &Frame, cx: &Context<Self>) -> AnyElement {
        let label: SharedString = t!("sessions-title").into();
        let ghost = label.clone();
        control_with_id(("tab", tab_id.0), Role::Tab, label.clone())
            .debug_selector(move || format!("tab-{}", tab_id.0))
            .flex_none()
            .h(rems_from_px(look::TAB_HEIGHT))
            .px(rems_from_px(4.))
            .flex()
            .items_center()
            .rounded(rems_from_px(look::HOVER_RADIUS))
            .text_size(rems_from_px(look::TEXT_LABEL))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(frame.chrome.secondary)
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.with_model(cx, move |ws, _| drop(ws.select(tab_id)))))
            .on_drag(Dragged::Tab(tab_id), move |drag, _, _, cx| {
                let drag = *drag;
                shell::shell(cx).update(cx, |shell, _| shell.begin_drag(drag));
                let ghost = ghost.clone();
                cx.new(|_| DragGhost(ghost))
            })
            .into_any_element()
    }

    /// Where the account switcher is mounted, at the foot of the sidebar
    /// under the list: built separately; nothing until it is there.
    fn sidebar_foot(&self, _shell: &Shell, _cx: &Context<Self>) -> Option<AnyElement> {
        None
    }
}
