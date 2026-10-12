//! One tab in a group's strip: its label, the dots beside it, its menu.

use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, Theme, menu::ContextMenuExt as _};
use gpui_kit::{AnyElement, Context, Role, SharedString, Window, div, prelude::*};
use molf_layout::{Content, GroupId, Place};

use super::{Targets, WindowView};
use crate::gui::scale::rems_from_px;
use crate::gui::{
    control::control_with_id,
    shell::{self, Dragged, Shell},
    table::HERE,
    voice,
};
use crate::t;

/// What a dragged tab shows under the cursor.
struct DragGhost(SharedString);

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px_2()
            .py_1()
            .rounded(rems_from_px(4.))
            .bg(theme.secondary)
            .border_1()
            .border_color(theme.border)
            .text_color(theme.foreground)
            .text_sm()
            .child(self.0.clone())
    }
}

/// What every tab of one strip shares.
pub(super) struct Strip<'a> {
    pub group: GroupId,
    /// The index of the group's selected tab.
    pub selected: usize,
    /// The group is the window's active one: its selected tab carries the
    /// accent.
    pub active: bool,
    pub shell: &'a Shell,
    pub targets: &'a Targets,
}

impl WindowView {
    /// The `i`-th tab of `strip`.
    pub(super) fn tab(&self, strip: &Strip, i: usize, tab: &molf_layout::Tab, cx: &Context<Self>) -> AnyElement {
        let Strip { group, active, shell, targets, .. } = *strip;
        let selected = strip.selected == i;
        let theme: &Theme = cx.theme();
        let tab_id = tab.id;
        let key = tab.session();
        let session = key.and_then(|s| shell.session(s));
        let label: SharedString = match tab.content {
            Content::SessionList => t!("sessions-title").into(),
            Content::Session(_) => session.map(|s| s.name.clone()).unwrap_or_default().into(),
        };
        // The agent's dot on the tab as in the list (W4, S8).
        let dot = session.and_then(|s| crate::gui::sessions::agent_dot(s, theme));
        // Where dictated text will go (V5): in the agent's place for the
        // few seconds it lasts.
        let dictating = shell
            .dictation()
            .filter(|dictation| key.is_some_and(|k| k == dictation.target.session))
            .map(|dictation| voice::target_dot(dictation, cx));
        let bell = key.is_some_and(|k| shell.bell(k));
        // A tab whose close only hides it — a pinned session's, the list's,
        // one on a computer out of reach (D115) — says so: a dash, not a
        // cross.
        let hides = shell.closing_hides(tab_id);
        let pinned = key.zip(session).map(|(k, s)| (k, s.pinned));
        // A pin is the daemon's: without the line there is nobody to tell,
        // and the menu does not offer it (W28).
        let pinned = pinned.filter(|(k, _)| shell.connected_to(k.computer));
        let (close_icon, close_label) =
            if hides { (IconName::Minus, t!("tab-hide")) } else { (IconName::Close, t!("tab-close")) };
        let ghost = label.clone();
        let targets = targets.clone();
        let hover = theme.secondary_hover;
        control_with_id(("tab", tab_id.0), Role::Tab, label.clone())
            .debug_selector(move || format!("tab-{}", tab_id.0))
            .flex_none()
            .max_w(rems_from_px(220.))
            .px_3()
            .h_full()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .text_color(if selected { theme.tab_active_foreground } else { theme.tab_foreground })
            .when(selected, |d| d.bg(theme.tab_active))
            // Where the keyboard goes: the selected tab of the active
            // group carries the accent.
            .border_t_2()
            .border_color(if selected && active { theme.primary } else { gpui_kit::transparent_black() })
            .map(|tab| match dictating {
                Some(dictating) => tab.child(dictating),
                None => tab.children(dot),
            })
            .when(bell, |d| d.child(div().size(rems_from_px(7.)).rounded_full().bg(theme.warning)))
            .child(div().overflow_hidden().text_ellipsis().whitespace_nowrap().child(label))
            // Another computer's session says whose it is, after its name:
            // two sessions of one name on two machines are told apart
            // (D211). This machine's carry nothing.
            .children(key.filter(|k| k.computer != HERE).map(|k| {
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(SharedString::from(shell.computer_name(k.computer)))
            }))
            .child(
                control_with_id(("close", tab_id.0), Role::Button, close_label.clone())
                    .debug_selector(move || format!("close-{}", tab_id.0))
                    .p(rems_from_px(2.))
                    .rounded(rems_from_px(3.))
                    .text_color(theme.muted_foreground)
                    .hover(move |s| s.bg(hover))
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
                let mut menu = menu;
                if let Some((session, pinned)) = pinned {
                    let label = if pinned { t!("session-unpin") } else { t!("session-pin") };
                    menu =
                        menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            shell::later(cx, move |shell, cx| shell.toggle_pin(session, cx))
                        }))
                        .separator();
                }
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
