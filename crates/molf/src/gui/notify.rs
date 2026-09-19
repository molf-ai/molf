//! Requests for attention (P33): one system notification per transition into
//! "waiting" or "finished", and none when the person is already looking.

use gpui::Context;
use gpui_component::{WindowExt as _, notification::Notification};
use molf_proto::{AgentState, SessionInfo};
use molf_settings::gui::Notify;

use super::workspace::Workspace;
use crate::t;

pub fn agent_changed(workspace: &mut Workspace, before: Option<&SessionInfo>, now: &SessionInfo, cx: &mut Context<Workspace>) {
    let Some(agent) = now.agent.as_ref() else { return };
    let was = before.and_then(|s| s.agent.as_ref()).map(|a| (a.state, a.what.clone()));
    // A repeated hook that changes nothing is not a new request (P33).
    if was == Some((agent.state, agent.what.clone())) || agent.seen {
        return;
    }
    let wanted = workspace.settings.settings().agent.notify;
    let (title, body) = match (agent.state, wanted) {
        (AgentState::Waiting, Notify::Waiting | Notify::Done) => (t!("notify-waiting-title", name = now.name.as_str()), None),
        (AgentState::Done, Notify::Done) => (t!("notify-done-title", name = now.name.as_str()), None::<String>),
        _ => return,
    };
    // Suppressed only when that very session is the active tab of the focused
    // window. Another molf window in front does not hide it (P33).
    if workspace.is_in_front(now.id, cx) {
        return;
    }
    let _ = body;
    let session = now.id;
    let handle = workspace
        .last_active
        .and_then(|w| workspace.windows.get(&w))
        .or_else(|| workspace.windows.values().next())
        .and_then(|record| record.handle);
    let Some(handle) = handle else { return };
    let here = workspace.last_active;
    let entity = cx.entity();
    let _ = handle.update(cx, |_, window, cx| {
        // In the window and through the desktop's portal; when the portal is
        // not there the mark in the list and on the tab still is.
        let note = Notification::info(title).in_app_and_system().on_click(move |_, _, cx| {
            // A notification that outlived its session opens nothing.
            entity.update(cx, |ws, cx| {
                if ws.session(session).is_some()
                    && let Some(here) = here.or_else(|| ws.windows.keys().next().copied())
                {
                    ws.activate_session(session, here, cx);
                }
            });
        });
        window.push_notification(note, cx);
    });
}
