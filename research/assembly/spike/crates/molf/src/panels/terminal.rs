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
};
use molf_model::{TabId, WindowId};

use crate::{t, terminal_view::TerminalView, workspace::Workspace};

pub const NAME: &str = "Terminal";

pub struct TerminalPanel {
    pub tab: TabId,
    pub window: WindowId,
    pub view: Entity<TerminalView>,
    workspace: Entity<Workspace>,
    /// Set while the panel is carried to another window: the dock will say
    /// "removed", and that must not close the session.
    pub moving: bool,
}

impl TerminalPanel {
    pub fn new(tab: TabId, window: WindowId, view: Entity<TerminalView>, workspace: Entity<Workspace>) -> Self {
        Self { tab, window, view, workspace, moving: false }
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

    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.moving {
            return;
        }
        let (workspace, tab) = (self.workspace.clone(), self.tab);
        cx.defer(move |cx| workspace.update(cx, |ws, cx| ws.close_tab(tab, cx)));
    }
}

impl Panel for TerminalPanel {
    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        let ws = self.workspace.read(cx);
        Some(SharedString::from(ws.tabs.get(&self.tab).map(|t| t.label()).unwrap_or_else(|| t!("tab-untitled"))))
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ws = self.workspace.read(cx);
        let tab = ws.tabs.get(&self.tab);
        let label = tab.map(|t| t.label()).unwrap_or_else(|| t!("tab-untitled"));
        let color = tab.and_then(|t| ws.projects.get(&t.project)).map(|p| ws.palette(p.color, cx));
        let agent = tab.is_some_and(|t| t.agent.is_some());
        h_flex()
            .gap(px(8.))
            .items_center()
            .when_some(color, |el, color| el.child(div().w(px(7.)).h(px(7.)).rounded(px(2.)).bg(color).flex_none()))
            .child(SharedString::from(label))
            .when(agent, |el| el.child(div().w(px(6.)).h(px(6.)).rounded(px(3.)).bg(color.unwrap_or(gpui::white())).flex_none()))
    }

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
                        let cwd = ws.tabs.get(&tab).map(|t| t.cwd.clone()).unwrap_or_else(crate::workspace::home);
                        ws.new_terminal(window, cwd, None, None, cx);
                    });
                }),
        ])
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
