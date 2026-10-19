//! A past conversation deleted for good, and its Undo (D444). The daemon
//! moves its files into a trash of its own; the window takes its line out
//! at once, says what went with an Undo for [`UNDO_FOR`], and on the Undo
//! asks for it back and lists it again.

use std::time::Duration;

use gpui_kit::component::{Sizable as _, WindowExt as _, button::Button, notification::Notification};
use gpui_kit::{AnyWindowHandle, App, Context, InteractiveElement as _, SharedString};
use molf_proto::{Call, CallResult, Conversation, ConversationFailure, DeletedConversation, WhichConversation};

use crate::{
    gui::{
        shell::{self, Shell},
        table::{HostId, Key, wire},
    },
    t,
};

/// How long the Undo is offered: longer than a worktree's ten seconds
/// (D317) — a conversation goes from a menu the eye has already left.
pub(crate) const UNDO_FOR: Duration = Duration::from_secs(15);

/// The id of the Undo toasts: one per delete, by the trash's name for it.
struct UndoDelete;

/// What was deleted, for the words about it.
enum Deleted {
    /// A conversation's line, or the head's menu: by its title.
    Listed { id: String, title: String },
    /// "Stop and delete": by its session's name.
    Session { name: String },
}

impl Shell {
    /// "Delete" in the menu of a conversation's line or of its project's
    /// head: out of the list at once, out of the host's folders by its
    /// daemon.
    pub fn delete_conversation(&mut self, host: HostId, conversation: &Conversation, cx: &mut Context<Self>) {
        let (id, title) = (conversation.id.clone(), conversation.title.clone());
        self.conversations.delete(host, &id);
        cx.notify();
        let which = WhichConversation::Listed {
            agent: conversation.agent.clone(),
            id: id.clone(),
            config_dir: conversation.config_dir.clone(),
        };
        self.request(host, Call::DeleteConversation { conversation: which }, move |shell, result, cx| {
            shell.deleted(host, result, Deleted::Listed { id, title }, cx)
        });
    }

    /// "Stop and delete" (D444): the session stops, and the conversation
    /// its agent was in goes with it — which one, only the daemon knows.
    pub fn stop_and_delete(&mut self, session: Key, incarnation: u32, _: &mut Context<Self>) {
        let name = self.session(session).map(|info| info.name.clone()).unwrap_or_default();
        let which = WhichConversation::Session { session: wire(session), incarnation };
        self.request(session.host, Call::DeleteConversation { conversation: which }, move |shell, result, cx| {
            shell.deleted(session.host, result, Deleted::Session { name }, cx)
        });
    }

    fn deleted(&mut self, host: HostId, result: CallResult, what: Deleted, cx: &mut Context<Self>) {
        let failure = match result {
            CallResult::ConversationDeleted(deleted) => {
                self.conversations.delete(host, &deleted.id);
                cx.notify();
                let text = match &what {
                    Deleted::Listed { title, .. } => t!("conversation-deleted", title = title.as_str()),
                    Deleted::Session { name } => t!("conversation-stopped-deleted", name = name.as_str()),
                };
                self.offer_undo(host, deleted, text, cx);
                return;
            }
            CallResult::ConversationRefused(why) => Some(why),
            CallResult::Error(error) => {
                self.fail(host, &error, cx);
                None
            }
            _ => return,
        };
        // Refused: back in the list, as its daemon still lists it.
        if let Deleted::Listed { id, .. } = &what {
            self.conversations.undelete(host, id);
            self.ask_conversations(Some(host), true, cx);
        }
        if let Some(why) = failure {
            self.notice(refusal(&why, &what), cx);
        }
    }

    /// The Undo: back in the host's folders, and so in the list again.
    pub fn restore_conversation(&mut self, host: HostId, deleted: DeletedConversation, _: &mut Context<Self>) {
        let DeletedConversation { id, trashed } = deleted;
        self.request(host, Call::RestoreConversation { trashed }, move |shell, result, cx| match result {
            CallResult::Ok => {
                shell.conversations.undelete(host, &id);
                shell.ask_conversations(Some(host), true, cx);
            }
            CallResult::ConversationRefused(why) => shell.notice(restore_refusal(&why), cx),
            CallResult::Error(error) => shell.fail(host, &error, cx),
            _ => {}
        });
    }

    /// The toast with its Undo, in the active window.
    fn offer_undo(&mut self, host: HostId, deleted: DeletedConversation, text: String, cx: &mut Context<Self>) {
        let Some(handle) = self.handle(self.layout.model().active_window()) else { return };
        // Outside the shell's update: the toast is the window's.
        cx.defer(move |cx| undo_toast(host, deleted, text, handle, cx));
    }
}

fn undo_toast(host: HostId, deleted: DeletedConversation, text: String, handle: AnyWindowHandle, cx: &mut App) {
    let id = SharedString::from(deleted.trashed.clone());
    let undo_id = id.clone();
    let note = Notification::info(text).id1::<UndoDelete>(id.clone()).action(move |_, _, _| {
        let (deleted, undo_id) = (deleted.clone(), undo_id.clone());
        Button::new("conversation-undo")
            .debug_selector(|| "conversation-undo".into())
            .label(t!("conversation-undo"))
            .small()
            .on_click(move |_, window, cx| {
                let deleted = deleted.clone();
                window.remove_notification1::<UndoDelete>(undo_id.clone(), cx);
                shell::later(cx, move |shell, cx| shell.restore_conversation(host, deleted, cx));
            })
    });
    let _ = handle.update(cx, |_, window, cx| window.push_notification(note, cx));
    cx.spawn(async move |cx| {
        cx.background_executor().timer(UNDO_FOR).await;
        let _ = handle.update(cx, |_, window, cx| window.remove_notification1::<UndoDelete>(id, cx));
    })
    .detach();
}

/// Why nothing was deleted, in the words of what was asked.
fn refusal(why: &ConversationFailure, what: &Deleted) -> String {
    match what {
        Deleted::Listed { title, .. } => {
            let title = title.as_str();
            match why {
                ConversationFailure::Running => t!("conversation-delete-running", title = title),
                ConversationFailure::NotFound => t!("conversation-delete-gone", title = title),
                ConversationFailure::Io { said } => {
                    t!("conversation-delete-failed", title = title, detail = said.as_str())
                }
                ConversationFailure::Outside
                | ConversationFailure::Occupied
                | ConversationFailure::NoConversation
                | ConversationFailure::DidNotStop => t!("conversation-delete-outside", title = title),
            }
        }
        // The session has stopped whatever became of its conversation.
        Deleted::Session { name } => {
            let name = name.as_str();
            match why {
                ConversationFailure::NoConversation => t!("stop-delete-none", name = name),
                ConversationFailure::DidNotStop => t!("stop-delete-did-not-stop", name = name),
                ConversationFailure::Running => t!("stop-delete-running", name = name),
                ConversationFailure::Io { said } => t!("stop-delete-failed", name = name, detail = said.as_str()),
                ConversationFailure::NotFound | ConversationFailure::Outside | ConversationFailure::Occupied => {
                    t!("stop-delete-kept", name = name)
                }
            }
        }
    }
}

/// Why the Undo put nothing back.
fn restore_refusal(why: &ConversationFailure) -> String {
    match why {
        ConversationFailure::Occupied => t!("conversation-restore-occupied"),
        ConversationFailure::Io { said } => t!("conversation-restore-failed", detail = said.as_str()),
        _ => t!("conversation-restore-gone"),
    }
}
