//! A client's copy of one chat (D292): the conversation as the daemon sent
//! it, and the messages this client sent that the conversation does not
//! show yet. The window and the phone hold one per chat they show, and draw
//! from it; neither decides anything of its own about what is in it.
//!
//! A message sent goes in at once as pending — the person sees it the moment
//! they press Enter, however far the daemon is — and leaves when the
//! transcript brings it back as the person's message.

pub mod models;

use molf_proto::{ChatItem, ChatLive, NoteKind};

/// What became of an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// Taken in; whether anything shown changed.
    Taken { changed: bool },
    /// It starts after items this copy never had: only a fresh attach can
    /// fill the gap (`ChatAttach` again).
    Gap,
}

/// Where a message of this client's is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sending {
    /// On its way to the daemon.
    Out,
    /// In the agent's input; the agent has not written it down yet — it is
    /// busy, or the message is queued behind its turn.
    Delivered,
    /// Refused: it never reached the agent, and the person may send it
    /// again.
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub id: u64,
    pub text: String,
    pub state: Sending,
}

#[derive(Debug, Default)]
pub struct ChatStore {
    /// The number of `items[0]` in the conversation.
    first: u64,
    items: Vec<ChatItem>,
    live: ChatLive,
    /// Moves with every change of what is shown: a view keeps what it
    /// derived against it.
    revision: u64,
    /// Whether any update has come since the last (re)attach.
    received: bool,
    pending: Vec<Pending>,
    next: u64,
    /// Pending messages the conversation has brought back since the last
    /// `take_settled`: the pending one's id, and the number of the item it
    /// became — what a client that drew it from its own copy (a picture
    /// sent, D361) keeps drawing it by.
    settled: Vec<(u64, u64)>,
}

impl ChatStore {
    pub fn items(&self) -> &[ChatItem] {
        &self.items
    }

    /// The number of the first item held.
    pub fn first(&self) -> u64 {
        self.first
    }

    pub fn live(&self) -> &ChatLive {
        &self.live
    }

    pub fn pending(&self) -> &[Pending] {
        &self.pending
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether the daemon has said anything since the chat was attached:
    /// before, an empty chat is "loading", not "empty".
    pub fn received(&self) -> bool {
        self.received
    }

    /// One `Update::Chat`.
    pub fn apply(&mut self, reset: bool, first: u64, items: Vec<ChatItem>, live: ChatLive) -> Applied {
        let end = self.first + self.items.len() as u64;
        // What is news, and the number of the first of it.
        let (from, new): (u64, Vec<ChatItem>) = if reset {
            // What a fresh copy has that the old one had already said is
            // not news for the pending messages.
            let known = items.len().min(self.items.len());
            let new = if self.first == first && self.items.get(..known) == items.get(..known) {
                (first + known as u64, items[known..].to_vec())
            } else {
                (first, items.clone())
            };
            self.first = first;
            self.items = items;
            new
        } else if first >= self.first && first <= end {
            let keep = (first - self.first) as usize;
            self.items.truncate(keep);
            self.items.extend(items.iter().cloned());
            (first, items)
        } else {
            return Applied::Gap;
        };
        let changed = reset || !new.is_empty() || live != self.live || !self.received;
        self.received = true;
        self.live = live;
        self.settle(from, &new);
        if changed {
            self.revision += 1;
        }
        Applied::Taken { changed }
    }

    /// The chat is attached again: what comes next starts it over.
    pub fn reattached(&mut self) {
        self.received = false;
        self.revision += 1;
    }

    /// A message this client is sending; its id names it in `delivered` and
    /// `refused`.
    pub fn send(&mut self, text: String) -> u64 {
        self.next += 1;
        self.pending.push(Pending { id: self.next, text, state: Sending::Out });
        self.revision += 1;
        self.next
    }

    /// Which pending messages became which items since this was last
    /// asked: `(pending id, item number)`.
    pub fn take_settled(&mut self) -> Vec<(u64, u64)> {
        std::mem::take(&mut self.settled)
    }

    /// The daemon put it into the agent's input.
    pub fn delivered(&mut self, id: u64) {
        self.mark(id, Sending::Delivered);
    }

    /// The daemon refused it.
    pub fn refused(&mut self, id: u64) {
        self.mark(id, Sending::Refused);
    }

    /// A refused message the person put away, or sent again as a new one.
    pub fn forget(&mut self, id: u64) {
        let before = self.pending.len();
        self.pending.retain(|pending| pending.id != id);
        if self.pending.len() != before {
            self.revision += 1;
        }
    }

    fn mark(&mut self, id: u64, state: Sending) {
        if let Some(pending) = self.pending.iter_mut().find(|pending| pending.id == id) {
            pending.state = state;
            self.revision += 1;
        }
    }

    /// The person's messages that came in: each takes the pending one it
    /// is — or, written down differently than it was typed (a long paste),
    /// the oldest one delivered. A command sent from here comes back as a
    /// command (D360), and takes only the one it is: a command typed in the
    /// terminal meanwhile is not the message on its way.
    fn settle(&mut self, from: u64, new: &[ChatItem]) {
        for (number, item) in (from..).zip(new) {
            let (text, command) = match item {
                ChatItem::User { text, .. } => (text, false),
                ChatItem::Note { note: NoteKind::Command, text, .. } => (text, true),
                _ => continue,
            };
            let said = normal(text);
            let index = self
                .pending
                .iter()
                .position(|pending| pending.state != Sending::Refused && normal(&pending.text) == said)
                .or_else(|| {
                    if command {
                        return None;
                    }
                    self.pending.iter().position(|pending| pending.state == Sending::Delivered)
                });
            if let Some(index) = index {
                let pending = self.pending.remove(index);
                self.settled.push((pending.id, number));
            }
        }
    }
}

/// A message as compared: its words, whatever the whitespace around and
/// between them, and its pictures whatever their numbers — the agent counts
/// its pictures across the conversation, the composer from one (D361).
fn normal(text: &str) -> String {
    const MARK: &str = "[Image #";
    let mut unnumbered = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(MARK) {
        let after = &rest[start + MARK.len()..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && after[digits..].starts_with(']') {
            unnumbered.push_str(&rest[..start]);
            unnumbered.push_str("[Image #]");
            rest = &after[digits + 1..];
        } else {
            unnumbered.push_str(&rest[..start + MARK.len()]);
            rest = after;
        }
    }
    unnumbered.push_str(rest);
    unnumbered.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str) -> ChatItem {
        ChatItem::User { text: text.into(), images: 0 }
    }

    fn command(text: &str) -> ChatItem {
        ChatItem::Note { note: NoteKind::Command, text: text.into(), detail: String::new() }
    }

    #[test]
    fn a_command_sent_from_here_comes_back_as_a_command_and_takes_only_itself() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        let message = store.send("a long message".into());
        let compact = store.send("/compact".into());
        store.delivered(message);
        store.delivered(compact);
        store.apply(false, 0, vec![command("/model sonnet")], ChatLive::default());
        assert_eq!(store.pending().len(), 2, "a command typed in the terminal is neither of them");
        store.apply(false, 1, vec![command("/compact")], ChatLive::default());
        assert_eq!(store.pending().iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["a long message"]);
    }

    fn answer(text: &str) -> ChatItem {
        ChatItem::Assistant { text: text.into() }
    }

    #[test]
    fn updates_extend_the_copy_and_a_gap_asks_for_a_fresh_one() {
        let mut store = ChatStore::default();
        assert!(!store.received());
        assert_eq!(
            store.apply(true, 0, vec![user("a"), answer("b")], ChatLive::default()),
            Applied::Taken { changed: true }
        );
        assert!(store.received());
        store.apply(false, 2, vec![user("c")], ChatLive::default());
        assert_eq!(store.items().len(), 3);
        assert_eq!(store.apply(false, 5, vec![user("far")], ChatLive::default()), Applied::Gap);
        assert_eq!(store.apply(false, 3, vec![], ChatLive::default()), Applied::Taken { changed: false });
        // A reset from a later number: what was shed is gone.
        store.apply(true, 500, vec![user("x")], ChatLive::default());
        assert_eq!((store.first(), store.items().len()), (500, 1));
    }

    #[test]
    fn a_sent_message_shows_at_once_and_leaves_when_the_transcript_has_it() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        let id = store.send("fix the  build\n".into());
        assert_eq!(store.pending()[0].state, Sending::Out);
        store.delivered(id);
        assert_eq!(store.pending()[0].state, Sending::Delivered);
        store.apply(false, 0, vec![answer("unrelated")], ChatLive::default());
        assert_eq!(store.pending().len(), 1, "the agent's words are not the message");
        store.apply(false, 1, vec![user("fix the build")], ChatLive::default());
        assert!(store.pending().is_empty(), "the same words, whatever the spaces");
    }

    #[test]
    fn a_message_written_down_differently_takes_the_oldest_delivered() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        let first = store.send("a very long paste".into());
        let second = store.send("next".into());
        store.delivered(first);
        store.delivered(second);
        store.apply(false, 0, vec![user("[Pasted text #1 +40 lines]")], ChatLive::default());
        assert_eq!(store.pending().iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["next"]);
    }

    #[test]
    fn a_message_with_pictures_is_known_by_its_words_and_says_what_it_became() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![answer("hi")], ChatLive::default());
        // Not delivered yet, and another one that is: only its words can
        // tell the message.
        let id = store.send("[Image #1] what is wrong".into());
        let other = store.send("next".into());
        store.delivered(other);
        let back = ChatItem::User { text: "[Image #4] what is wrong".into(), images: 1 };
        store.apply(false, 1, vec![answer("thinking"), back], ChatLive::default());
        assert_eq!(store.pending().iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["next"]);
        assert_eq!(store.take_settled(), [(id, 2)], "the picture's message is item 2");
        assert!(store.take_settled().is_empty(), "said once");
        assert_eq!(normal("[Image #12]  see [Image #x]"), "[Image #] see [Image #x]");
    }

    #[test]
    fn a_refused_message_stays_until_put_away() {
        let mut store = ChatStore::default();
        let id = store.send("too soon".into());
        store.refused(id);
        store.apply(true, 0, vec![user("something else")], ChatLive::default());
        assert_eq!(store.pending()[0].state, Sending::Refused);
        store.forget(id);
        assert!(store.pending().is_empty());
    }

    #[test]
    fn a_reattach_that_repeats_the_conversation_does_not_take_pending_messages() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![user("same")], ChatLive::default());
        let id = store.send("same".into());
        store.delivered(id);
        store.reattached();
        store.apply(true, 0, vec![user("same")], ChatLive::default());
        assert_eq!(store.pending().len(), 1, "the old message again is not the new one");
        store.apply(false, 1, vec![user("same")], ChatLive::default());
        assert!(store.pending().is_empty());
    }
}
