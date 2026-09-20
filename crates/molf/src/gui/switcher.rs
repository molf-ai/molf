//! A projection of the daemon's sessions, ordered by local use (P20/P40).
//! Selecting a row changes placement or focus; it never changes a session's
//! project, working directory, process, or the order in Projects.

use gpui::{App, AppContext as _, Context, Entity, Focusable as _, Render, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, WindowExt as _, Sizable as _, button::Button, command::{Command, CommandItem, CommandState}, h_flex, v_flex};
use molf_keymap::actions::projects::BringSelected;
use molf_proto::SessionId;
use crate::t;
use super::{palette::fuzzy_score, state::WindowId, workspace::{MapChanged, Workspace, short_path}};

struct Switcher {
    workspace: Entity<Workspace>,
    window: WindowId,
    search: Entity<CommandState>,
    visible: Vec<SessionId>,
    _subscriptions: Vec<Subscription>,
}

pub fn open(workspace: Entity<Workspace>, id: WindowId, window: &mut Window, cx: &mut App) {
    let search = cx.new(|cx| CommandState::new(window, cx));
    let view = cx.new(|cx| {
        let subscriptions = vec![
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.subscribe(&workspace, |_, _, _: &MapChanged, cx| cx.notify()),
        ];
        Switcher { workspace, window: id, search: search.clone(), visible: Vec::new(), _subscriptions: subscriptions }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let view = view.clone();
        dialog.w(px(660.)).p_0().close_button(false).content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| search.focus_handle(cx).focus(window, cx));
}

impl Switcher {
    fn confirm(&mut self, index: usize, bring: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.visible.get(index).copied() else { return };
        if self.workspace.read(cx).session(session).is_none() { return; }
        window.close_dialog(cx);
        let (workspace, here) = (self.workspace.clone(), self.window);
        // Moving may touch this very window. Wait until neither the modal
        // nor the window is leased by its input callback (see F3/F6).
        cx.defer(move |cx| workspace.update(cx, |ws, cx| {
            if bring { ws.show_session(session, here, None, cx); }
            else { ws.activate_session(session, here, cx); }
        }));
    }

    fn bring(&mut self, _: &BringSelected, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.search.read(cx).selected_index() {
            self.confirm(index.row, true, window, cx);
        }
    }
}

impl Render for Switcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).query(cx);
        let ws = self.workspace.read(cx);
        let mut sessions: Vec<_> = ws.sessions.iter().collect();
        sessions.sort_by_key(|session| ws.recent.iter().position(|id| *id == session.id).unwrap_or(usize::MAX));
        self.visible.clear();
        let items: Vec<_> = sessions.into_iter().filter_map(|session| {
            let project = session.home.as_ref().and_then(|root| ws.project(root.as_path())).map(|project| project.name.as_str()).unwrap_or("");
            let branch = session.branch.as_deref().unwrap_or("");
            let searchable = format!("{} {} {} {} {}", session.name, project, session.cwd.display(), branch, session.title);
            fuzzy_score(&query, &searchable)?;
            self.visible.push(session.id);
            let label = SharedString::from(session.name.clone());
            let directory = short_path(session.cwd.as_path());
            let detail = match session.branch.as_deref() {
                Some(branch) => t!("session-folder-branch", folder = directory.as_str(), branch = branch),
                None => directory,
            };
            let detail = SharedString::from(detail);
            let project = SharedString::from(project.to_string());
            let title = SharedString::from(session.title.clone());
            let owner = ws.tab_of(session.id).and_then(|tab| tab.window);
            let location = match owner {
                Some(id) if id != self.window => t!("session-in-window", n = id.0),
                None => t!("switcher-hidden"),
                _ => String::new(),
            };
            let location = SharedString::from(location);
            Some(CommandItem::new().label(label.clone()).child(move |_, cx| {
                v_flex().w_full().gap(px(3.)).child(
                    h_flex().w_full().gap(px(12.)).child(div().flex_1().child(label.clone())).child(div().text_xs().text_color(cx.theme().muted_foreground).child(location.clone()))
                ).child(div().text_xs().text_color(cx.theme().muted_foreground).child(detail.clone()))
                 .when(!project.is_empty(), |row| row.child(div().text_xs().child(project.clone())))
                 .when(!title.is_empty(), |row| row.child(div().text_xs().text_color(cx.theme().muted_foreground).child(title.clone())))
            }))
        }).collect();
        let owner = cx.weak_entity();
        let bring_owner = owner.clone();
        div().key_context("SessionSwitcher").on_action(cx.listener(Self::bring)).child(
            Command::new(&self.search).bordered(false).filterable(false).placeholder(t!("switcher-placeholder")).max_h(px(420.)).items(items)
                .empty(|_, _, _| div().p_4().child(t!("switcher-empty")))
                .footer(move |_, _, _| {
                    let bring_owner = bring_owner.clone();
                    h_flex().w_full().p_2().gap(px(12.)).child(div().flex_1().text_xs().child(t!("switcher-help")))
                        .child(Button::new("bring-session").small().label(t!("cmd-projects-bring-selected"))
                            .tooltip_with_action(t!("cmd-projects-bring-selected"), &BringSelected, None)
                            .on_click(move |_, window, cx| { let _ = bring_owner.update(cx, |this, cx| this.bring(&BringSelected, window, cx)); }))
                })
                .on_query(cx.listener(|_, _, _, cx| cx.notify()))
                .on_confirm(move |index, window, cx| { let _ = owner.update(cx, |this, cx| this.confirm(index.row, false, window, cx)); })
        )
    }
}
