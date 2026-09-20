//! Questions with one consequence, and the two small forms: a new project and
//! "Move to…" (P1, P19, T6, DM5).

use std::{path::PathBuf, rc::Rc};

use gpui::{App, AppContext as _, Context, Entity, Focusable as _, SharedString, Window, div, prelude::*, px};
use gpui_component::{
    ActiveTheme as _, Disableable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    command::{Command, CommandItem, CommandState},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use molf_proto::{Call, CallResult, InputEvent as WireInput, PathCheck, SessionId};

use super::{
    state::WindowId,
    workspace::{Workspace, short_path},
};
use crate::t;

/// A question with one consequence.
pub fn confirm(window: &mut Window, cx: &mut App, title: String, question: String, then: impl Fn(&mut App) + 'static) {
    let then = Rc::new(then);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let then = then.clone();
        alert.confirm().title(SharedString::from(title.clone())).description(SharedString::from(question.clone())).on_ok(move |_, window, cx| {
            // Restore focus before the action. An animated deferred close can
            // otherwise reclaim focus after the person's next navigation key.
            window.close_dialog(cx);
            then(cx);
            false
        })
    });
}

/// Ending a session with a known living agent asks first; closing a tab never
/// does (P19).
pub fn close_session(workspace: &Entity<Workspace>, session: SessionId, window: &mut Window, cx: &mut App) {
    let (alive, name, incarnation) = {
        let ws = workspace.read(cx);
        match ws.session(session) {
            Some(info) => (ws.agent_alive(session), info.name.clone(), info.incarnation),
            None => return,
        }
    };
    let workspace = workspace.clone();
    if alive {
        confirm(window, cx, t!("confirm-close-title"), t!("confirm-close-session", name = name.as_str()), move |cx| {
            workspace.update(cx, |ws, cx| ws.close_session(session, incarnation, cx));
        });
    } else {
        workspace.update(cx, |ws, cx| ws.close_session(session, incarnation, cx));
    }
}

pub fn close_project_sessions(workspace: &Entity<Workspace>, root: PathBuf, window: &mut Window, cx: &mut App) {
    // The question applies to this snapshot, not sessions added while it is open.
    let (sessions, any_agent, name) = {
        let ws = workspace.read(cx);
        let any = ws.sessions.iter().any(|s| s.home.as_ref().is_some_and(|h| h.as_path() == root) && ws.agent_alive(s.id));
        let sessions: Vec<_> = ws.sessions.iter().filter(|s| s.home.as_ref().is_some_and(|h| h.as_path() == root)).map(|s| (s.id, s.incarnation)).collect();
        (sessions, any, ws.project(&root).map(|p| p.name.clone()).unwrap_or_default())
    };
    let workspace = workspace.clone();
    if any_agent {
        // One question for all of them.
        confirm(window, cx, t!("confirm-close-title"), t!("confirm-close-project", project = name.as_str()), move |cx| {
            workspace.update(cx, |ws, cx| {
                for &(session, incarnation) in &sessions { ws.close_session(session, incarnation, cx); }
            });
        });
    } else {
        workspace.update(cx, |ws, cx| {
            for &(session, incarnation) in &sessions { ws.close_session(session, incarnation, cx); }
        });
    }
}

/// The project leaves the list; its sessions stay open and become free ones
/// (P2) — so the question is asked only when there are any.
pub fn remove_project(workspace: &Entity<Workspace>, root: PathBuf, window: &mut Window, cx: &mut App) {
    let (sessions, name) = {
        let ws = workspace.read(cx);
        let Some(project) = ws.project(&root) else { return };
        (ws.sessions.iter().filter(|s| s.home.as_ref().is_some_and(|h| h.as_path() == root)).count(), project.name.clone())
    };
    let workspace = workspace.clone();
    if sessions > 0 {
        confirm(window, cx, t!("confirm-remove-title"), t!("confirm-remove-project", project = name.as_str()), move |cx| {
            workspace.update(cx, |ws, cx| ws.remove_project(root.clone(), cx));
        });
    } else {
        workspace.update(cx, |ws, cx| ws.remove_project(root, cx));
    }
}

/// "Quit and stop all sessions": the one way to end everything at once, and a
/// named agent gets a mention first (DM5, W25).
pub fn confirm_stop_everything(workspace: Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let (count, agent) = {
        let ws = workspace.read(cx);
        let running = ws.sessions.iter().filter(|s| s.lifecycle.is_running()).count();
        (running, ws.sessions.iter().find(|s| ws.agent_alive(s.id)).map(|s| s.name.clone()))
    };
    let mut body = t!("quit-stop-body", count = count);
    if let Some(name) = agent {
        body.push('\n');
        body.push_str(&t!("quit-stop-agents", name = name.as_str()));
    }
    confirm(window, cx, t!("quit-stop-title"), body, move |cx| workspace.update(cx, |ws, cx| ws.quit_and_stop(cx)));
}

/// A paste with line breaks (T6). The address was captured when the person
/// pasted: switching tabs while this is open does not send it elsewhere.
pub fn confirm_paste(workspace: &mut Workspace, session: SessionId, incarnation: u32, text: String, cx: &mut Context<Workspace>) {
    let handle = workspace.tab_of(session).and_then(|t| t.window).and_then(|w| workspace.windows.get(&w)).and_then(|r| r.handle);
    let Some(handle) = handle else { return };
    let lines = text.lines().count();
    let entity = cx.entity();
    let _ = handle.update(cx, |_, window, cx| {
        confirm(window, cx, t!("paste-confirm-title"), t!("paste-confirm-lines", count = lines), move |cx| {
            if let Some(client) = entity.read(cx).client(cx) {
                client.input(session, incarnation, WireInput::Paste { data: text.clone().into_bytes() });
            }
        });
    });
}

// ---------------------------------------------------------------- new project (P1)

struct NewProject {
    workspace: Entity<Workspace>,
    window: WindowId,
    path: Entity<InputState>,
    check: Option<PathCheck>,
    /// The check the answer on screen belongs to; an older answer is dropped.
    revision: u64,
    /// "Move to new project…": the session to file there once it exists.
    then_move: Option<SessionId>,
    _subscription: gpui::Subscription,
}

impl NewProject {
    fn recheck(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        // A valid answer belongs to the old text until this request returns.
        // Keeping it would let Enter create that old root while a new one is checked.
        self.check = None;
        cx.notify();
        let revision = self.revision;
        let typed = self.path.read(cx).value().to_string();
        let Some(client) = self.workspace.read(cx).client(cx) else { return };
        let reply = client.request(Call::CheckProjectPath { path: typed });
        cx.spawn(async move |this, cx| {
            let result = reply.await;
            let _ = this.update(cx, |dialog, cx| {
                if dialog.revision == revision
                    && let Ok(CallResult::PathCheck(check)) = result
                {
                    dialog.check = Some(check);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// What will come of it, said under the field before anything is made.
    fn verdict(&self) -> (String, bool) {
        match &self.check {
            None | Some(PathCheck::Empty) => (String::new(), false),
            Some(PathCheck::NoFolder) | Some(PathCheck::Unknown) => (t!("check-no-folder"), false),
            Some(PathCheck::Exists { name }) => (t!("check-exists", name = name.as_str()), false),
            Some(PathCheck::Inside { name, .. }) => (t!("check-inside", name = name.as_str()), false),
            Some(PathCheck::Git { root, branch }) => (
                match branch {
                    Some(branch) => t!("check-git-root", root = short_path(root.as_path()), branch = branch.as_str()),
                    None => t!("check-git-nobranch"),
                },
                true,
            ),
            Some(PathCheck::Folder { .. }) => (t!("check-folder"), true),
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = match &self.check {
            Some(PathCheck::Git { root, .. }) | Some(PathCheck::Folder { root }) => root.0.clone(),
            _ => return,
        };
        let then_move = self.then_move;
        self.workspace.update(cx, |ws, cx| ws.create_project(root, then_move, cx));
        window.close_dialog(cx);
    }
}

impl Render for NewProject {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (verdict, can_create) = self.verdict();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .key_context("NewProjectDialog")
            .gap(px(10.))
            .on_action(cx.listener(|this, _: &molf_keymap::registry::actions::projects::ConfirmDialog, window, cx| this.create(window, cx)))
            .child(div().text_sm().child(SharedString::from(t!("new-project-path"))))
            .child(
                h_flex().gap(px(6.)).child(div().flex_1().child(Input::new(&self.path))).child(
                    Button::new("browse").label(t!("new-project-browse")).on_click(cx.listener(|this, _, window, cx| {
                        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
                        let path = this.path.clone();
                        cx.spawn_in(window, async move |_, cx| {
                            if let Ok(Ok(Some(paths))) = chosen.await
                                && let Some(chosen) = paths.into_iter().next()
                            {
                                let _ = cx.update(|window, cx| path.update(cx, |state, cx| state.set_value(chosen.display().to_string(), window, cx)));
                            }
                        })
                        .detach();
                    })),
                ),
            )
            .child(div().h(px(18.)).text_xs().text_color(muted).child(SharedString::from(verdict)))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(6.))
                    .child(Button::new("cancel").label(t!("new-project-cancel")).on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(
                        Button::new("create")
                            .label(t!("new-project-create"))
                            .primary()
                            .disabled(!can_create)
                            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                    ),
            )
    }
}

/// The field starts with the root of the repository the active session's
/// folder stands in; without a repository, with that folder (P1). The daemon
/// works out which of the two from the path it is given.
pub fn new_project(workspace: Entity<Workspace>, here: WindowId, then_move: Option<SessionId>, window: &mut Window, cx: &mut App) {
    let start = {
        let ws = workspace.read(cx);
        let session = then_move.or_else(|| ws.windows.get(&here).and_then(|r| r.active_tab).and_then(|t| ws.tabs.get(&t)).and_then(|t| t.session()));
        session.and_then(|s| ws.session(s)).map(|s| s.cwd.display()).unwrap_or_else(|| super::workspace::home_dir().display().to_string())
    };
    let dialog = cx.new(|cx| {
        let path = cx.new(|cx| InputState::new(window, cx));
        path.update(cx, |state, cx| state.set_value(start, window, cx));
        let subscription = cx.subscribe(&path, |this: &mut NewProject, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.recheck(cx);
            }
        });
        let mut dialog = NewProject { workspace, window: here, path, check: None, revision: 0, then_move, _subscription: subscription };
        dialog.recheck(cx);
        dialog
    });
    let _ = dialog.read(cx).window;
    let path = dialog.read(cx).path.clone();
    window.open_dialog(cx, move |modal, _, _| {
        let dialog = dialog.clone();
        modal.title(SharedString::from(t!("new-project-title"))).w(px(520.)).content(move |content, _, _| content.child(dialog.clone()))
    });
    window.defer(cx, move |window, cx| path.focus_handle(cx).focus(window, cx));
}

/// "Move to…": explicit project selection, with the same keyboard behavior
/// as the command palette and session switcher.
pub fn move_picker(workspace: Entity<Workspace>, _: WindowId, session: SessionId, window: &mut Window, cx: &mut App) {
    let search = cx.new(|cx| CommandState::new(window, cx));
    let view = cx.new(|cx| {
        let subscription = cx.subscribe(&workspace, |_, _, _: &super::workspace::MapChanged, cx| cx.notify());
        MovePicker { workspace, session, search: search.clone(), visible: Vec::new(), _subscription: subscription }
    });
    window.open_dialog(cx, move |modal, _, _| {
        let view = view.clone();
        modal.w(px(520.)).p_0().close_button(false).content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| search.focus_handle(cx).focus(window, cx));
}

struct MovePicker {
    workspace: Entity<Workspace>,
    session: SessionId,
    search: Entity<CommandState>,
    visible: Vec<Option<PathBuf>>,
    _subscription: gpui::Subscription,
}

impl Render for MovePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).query(cx);
        let ws = self.workspace.read(cx);
        let home = ws.session(self.session).and_then(|s| s.home.as_ref()).map(|p| p.0.clone());
        let targets = ws.map.projects.iter().map(|p| (Some(p.root.0.clone()), p.name.clone()))
            .chain(std::iter::once((None, t!("group-no-project"))));
        self.visible.clear();
        let items = targets.filter_map(|(target, name)| {
            if target == home { return None; }
            let directory = target.as_ref().map(|p| short_path(p)).unwrap_or_default();
            super::palette::fuzzy_score(&query, &format!("{name} {directory}"))?;
            self.visible.push(target);
            let name = SharedString::from(name);
            let directory = SharedString::from(directory);
            Some(CommandItem::new().label(name.clone()).child(move |_, cx| {
                v_flex().child(name.clone()).when(!directory.is_empty(), |row| {
                    row.child(div().text_xs().text_color(cx.theme().muted_foreground).child(directory.clone()))
                })
            }))
        }).collect::<Vec<_>>();
        let owner = cx.weak_entity();
        Command::new(&self.search).bordered(false).filterable(false).placeholder(t!("picker-placeholder"))
            .max_h(px(360.)).items(items)
            .empty(|_, _, _| div().p_4().child(t!("picker-empty")))
            .on_query(cx.listener(|_, _, _, cx| cx.notify()))
            .on_confirm(move |index, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    let Some(target) = this.visible.get(index.row).cloned() else { return; };
                    if this.workspace.read(cx).session(this.session).is_none() { return; }
                    this.workspace.update(cx, |ws, cx| ws.move_session(this.session, target, cx));
                    window.close_dialog(cx);
                });
            })
    }
}
