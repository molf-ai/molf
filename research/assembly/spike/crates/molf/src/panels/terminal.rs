//! A terminal as a dock panel: the tab the user drags, the title the tab
//! shows, and the hooks the dock calls when the tab is activated or closed.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Window,
    div, prelude::*, px,
};
use gpui_component::{
    IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    menu::{PopupMenu, PopupMenuItem},
};
use molf_model::{TabId, WindowId};

use crate::{actions::MoveTabToWindow, t, terminal_view::TerminalView, workspace::Workspace};

pub const NAME: &str = "Terminal";

pub struct TerminalPanel {
    pub tab: TabId,
    pub window: WindowId,
    pub view: Entity<TerminalView>,
    workspace: Entity<Workspace>,
    /// Set while the panel is carried to another window: the dock will say
    /// "removed", and that must not close the session.
    pub moving: bool,
    /// Set when the removal is "Close session": the dock says the same
    /// "removed" for a closed tab, whose session runs on (D23).
    pub closing: bool,
}

impl TerminalPanel {
    pub fn new(tab: TabId, window: WindowId, view: Entity<TerminalView>, workspace: Entity<Workspace>) -> Self {
        Self { tab, window, view, workspace, moving: false, closing: false }
    }
}

impl EventEmitter<PanelEvent> for TerminalPanel {}

impl Focusable for TerminalPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.focus_handle(cx)
    }
}

impl BasePanel for TerminalPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }

    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(NAME);
        state.info = PanelInfo::panel(serde_json::json!({ "tab": self.tab.0 }));
        state
    }

    /// The dock is mid-update when it says so; the workspace hears it a tick
    /// later, when nothing is leased.
    fn set_active(&mut self, active: bool, _: &mut Window, cx: &mut Context<Self>) {
        if !active {
            return;
        }
        let (workspace, window, tab) = (self.workspace.clone(), self.window, self.tab);
        cx.defer(move |cx| workspace.update(cx, |ws, cx| ws.tab_activated(window, tab, cx)));
    }

    /// Out of the dock: carried elsewhere (nothing), closed for good, or
    /// closed as a tab with the session running on.
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.moving {
            return;
        }
        let (workspace, tab, closing) = (self.workspace.clone(), self.tab, self.closing);
        cx.defer(move |cx| {
            workspace.update(cx, |ws, cx| if closing { ws.close_tab(tab, cx) } else { ws.tab_hidden(tab, cx) })
        });
    }
}

impl Panel for TerminalPanel {
    /// None on purpose: with a name the dock draws the name and nothing
    /// else, and the tab needs its colour, its agent dot and its close
    /// button — all of which `title` draws.
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        None
    }

    /// The name (D21), never the terminal's title; the project's colour;
    /// the agent's presence; and the close that keeps the session (D23).
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ws = self.workspace.read(cx);
        let tab = ws.tabs.get(&self.tab);
        let label = tab.map(|t| t.label()).unwrap_or_else(|| t!("tab-untitled"));
        let color = tab.and_then(|t| t.home.as_ref()).and_then(|h| ws.projects.get(h)).map(|p| ws.palette(p.color, cx));
        let agent = tab.is_some_and(|t| t.agent.is_some());
        let (workspace, id) = (self.workspace.clone(), self.tab);
        h_flex()
            .gap(px(8.))
            .items_center()
            .when_some(color, |el, color| el.child(div().w(px(7.)).h(px(7.)).rounded(px(2.)).bg(color).flex_none()))
            .child(SharedString::from(label))
            .when(agent, |el| el.child(div().w(px(6.)).h(px(6.)).rounded(px(3.)).bg(color.unwrap_or(gpui::white())).flex_none()))
            .child(
                Button::new("close-tab")
                    .icon(IconName::Close)
                    .ghost()
                    .xsmall()
                    .tooltip(t!("tab-close"))
                    .on_click(move |_, _, cx| {
                        // Not a tab click: the tab would select itself first.
                        cx.stop_propagation();
                        workspace.update(cx, |ws, cx| ws.hide_session(id, cx));
                    }),
            )
    }

    /// "+" on the tab bar: a terminal beside this one, in its folder and
    /// under its project — the source rule (П4).
    fn toolbar_buttons(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<Vec<Button>> {
        let (workspace, window, tab) = (self.workspace.clone(), self.window, self.tab);
        Some(vec![
            Button::new("new-terminal")
                .icon(IconName::Plus)
                .ghost()
                .xsmall()
                .tooltip(t!("new-terminal"))
                .on_click(move |_, _, cx| {
                    workspace.update(cx, |ws, cx| {
                        let (cwd, home) = ws.tabs.get(&tab).map(|t| (t.cwd.clone(), t.home.clone())).unwrap_or_else(|| (crate::workspace::home_dir(), None));
                        ws.new_terminal(window, cwd, None, None, home, cx);
                    });
                }),
        ])
    }

    /// The tab group's own menu: where to file the session and where to
    /// show it. Flat, because a submenu needs the menu's own context and the
    /// dock hands over only ours.
    fn dropdown_menu(&mut self, menu: PopupMenu, _: &mut Window, cx: &mut Context<Self>) -> PopupMenu {
        let mut menu = menu;
        let ws = self.workspace.read(cx);
        let tab = self.tab;
        let home = ws.tabs.get(&tab).and_then(|t| t.home.clone());
        let mut projects: Vec<(std::path::PathBuf, String)> = ws.projects.values().map(|p| (p.root.clone(), p.name.clone())).collect();
        projects.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
        for (root, name) in projects {
            if home.as_ref() == Some(&root) {
                continue;
            }
            let workspace = self.workspace.clone();
            menu = menu.item(PopupMenuItem::new(t!("session-move-to", project = name.as_str())).on_click(move |_, _, cx| {
                let root = root.clone();
                workspace.update(cx, |ws, cx| ws.move_home(tab, Some(root), cx));
            }));
        }
        if home.is_some() {
            let workspace = self.workspace.clone();
            menu = menu.item(PopupMenuItem::new(t!("group-no-project")).on_click(move |_, _, cx| {
                workspace.update(cx, |ws, cx| ws.move_home(tab, None, cx));
            }));
        }
        let others = ws.other_windows(self.window);
        if !others.is_empty() {
            menu = menu.separator();
        }
        for other in others {
            menu = menu.menu(t!("session-move-to-window", n = other.0), Box::new(MoveTabToWindow { tab: tab.0, window: other.0 }));
        }
        menu
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}
