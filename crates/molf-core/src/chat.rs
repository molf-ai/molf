//! A client's copy of one chat (D292): the conversation as the daemon sent
//! it, and the messages this client sent that the conversation does not
//! show yet. The window and the phone hold one per chat they show, and draw
//! from it; neither decides anything of its own about what is in it.
//!
//! A message sent goes in at once as pending — the person sees it the moment
//! they press Enter, however far the daemon is — and leaves when the
//! transcript brings it back as the person's message.
//!
//! One the daemon put into the agent's input that the agent, at its prompt
//! all the while, does not write down within `TAKE_WITHIN` is said not
//! taken (D448): its Enter was lost, and nothing else would ever end the
//! wait. Sent again, it first has Enter pressed on what the agent's input
//! holds, and is typed anew only if that does not take it either (`again`).
//! The time is the client's to give — `delivered`, `agent`, `expire` — so
//! the rule is the same in the window and on the phone, and a test moves the
//! clock.

pub mod activity;
pub mod models;

use std::time::{Duration, Instant};

use molf_proto::{AgentState, ChatItem, ChatLive, NoteKind};

/// How long a delivered message may wait with the agent idle at its prompt
/// before it is said not taken (D448). The agent takes a message in a
/// moment and its transcript shows it within a second or two: fifteen is
/// far past any slow write, and short enough that the person is still
/// there.
pub const TAKE_WITHIN: Duration = Duration::from_secs(15);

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
    /// Delivered, but the agent sat at its prompt for `TAKE_WITHIN` and
    /// never wrote it down (D448): the person may send it again (`again`).
    /// Written down late, it still leaves as a delivered one does.
    NotTaken,
    /// Refused: it never reached the agent, and the person may send it
    /// again.
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub id: u64,
    pub text: String,
    pub state: Sending,
    /// When the daemon put it into the agent's input.
    delivered: Option<Instant>,
    /// Said not taken once, and sent again as an Enter on what the agent's
    /// input holds (D448): not taken after that, it is typed anew.
    pressed: bool,
}

/// What sending again does with a message stopped on its way (D448).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Again {
    /// Enter on the agent's input, which may hold the message still — both
    /// of the daemon's Enters lost, or a turn the person stopped gave it
    /// back: a `Submit` with no text, its answer told to `delivered` or
    /// `refused` as the message's own. Typed anew, it would be added to what
    /// is there and go as one message with it.
    Enter,
    /// Typed anew as a new message: the client forgets this one and sends
    /// the text — a refused message never reached the agent, and one the
    /// Enter did not take is not in its input.
    Anew(String),
}

impl Pending {
    /// When it was delivered, if it is counted against the agent at its
    /// prompt (D448). A command (`/compact`) or a shell command run in the
    /// agent (`!cargo build`) is not: the agent's program writes it down
    /// when it is done, and runs it with no hook of a turn — at a prompt
    /// that looks idle all the while.
    fn counted(&self) -> Option<Instant> {
        let command = matches!(self.text.trim_start().chars().next(), Some('/' | '!'));
        self.delivered.filter(|_| self.state == Sending::Delivered && !command)
    }
}

#[derive(Debug, Default)]
pub struct ChatStore {
    /// The number of `items[0]` in the conversation.
    first: u64,
    items: Vec<ChatItem>,
    activity: activity::Activity,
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
    /// Since when the agent sits at its prompt; `None` while it works,
    /// waits for an answer, or is not known to be there (D448).
    idle: Option<Instant>,
}

impl ChatStore {
    pub fn items(&self) -> &[ChatItem] {
        &self.items
    }

    /// Presentation shared by the window and phone, rebuilt only on item updates.
    pub fn activity(&self) -> &activity::Activity {
        &self.activity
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
        let items_changed = reset || !items.is_empty() || first < end;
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
        if items_changed {
            self.activity = activity::Activity::of(&self.items, self.first);
        }
        let changed = items_changed || live != self.live || !self.received;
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
        self.pending.push(Pending { id: self.next, text, state: Sending::Out, delivered: None, pressed: false });
        self.revision += 1;
        self.next
    }

    /// Which pending messages became which items since this was last
    /// asked: `(pending id, item number)`.
    pub fn take_settled(&mut self) -> Vec<(u64, u64)> {
        std::mem::take(&mut self.settled)
    }

    /// The daemon put it into the agent's input, at `now`.
    pub fn delivered(&mut self, id: u64, now: Instant) {
        if let Some(pending) = self.pending.iter_mut().find(|pending| pending.id == id) {
            pending.delivered = Some(now);
        }
        self.mark(id, Sending::Delivered);
    }

    /// What the agent does now, as its session says. Only an agent at its
    /// prompt — a turn done, or none begun — is counted against a delivered
    /// message (D448): a busy one may hold it until its turn ends, and a
    /// turn starts the count over, as it may be the turn that takes it. An
    /// agent known only by its process says nothing either way; nor does
    /// one the client cannot hear from — the chat let go, the link down —
    /// as the conversation could not show the message meanwhile: the client
    /// says `None` then, and the count starts over when it hears again.
    pub fn agent(&mut self, state: Option<AgentState>, now: Instant) {
        let idle = matches!(state, Some(AgentState::Present | AgentState::Done));
        match (idle, self.idle) {
            (true, None) => self.idle = Some(now),
            (false, Some(_)) => self.idle = None,
            _ => {}
        }
    }

    /// When the next delivered message is due to be said not taken, the
    /// agent staying as it is: when to `expire` next.
    pub fn deadline(&self) -> Option<Instant> {
        let idle = self.idle?;
        self.pending.iter().filter_map(Pending::counted).map(|delivered| delivered.max(idle) + TAKE_WITHIN).min()
    }

    /// Delivered messages whose time with the agent idle ran out by `now`,
    /// said not taken (D448); whether any was.
    pub fn expire(&mut self, now: Instant) -> bool {
        let Some(idle) = self.idle else { return false };
        let mut expired = false;
        for pending in &mut self.pending {
            if pending.counted().is_some_and(|delivered| delivered.max(idle) + TAKE_WITHIN <= now) {
                pending.state = Sending::NotTaken;
                expired = true;
            }
        }
        if expired {
            self.revision += 1;
        }
        expired
    }

    /// Send again (D448): a message not taken has Enter pressed on the
    /// agent's input first, and is on its way again until the daemon
    /// answers; one refused, or not taken after that Enter, is typed anew.
    /// `None` for a message that is not stopped on its way.
    pub fn again(&mut self, id: u64) -> Option<Again> {
        let pending = self.pending.iter_mut().find(|pending| pending.id == id)?;
        match pending.state {
            Sending::NotTaken if !pending.pressed => {
                pending.pressed = true;
                pending.state = Sending::Out;
                self.revision += 1;
                Some(Again::Enter)
            }
            Sending::NotTaken | Sending::Refused => Some(Again::Anew(pending.text.clone())),
            Sending::Out | Sending::Delivered => None,
        }
    }

    /// The daemon refused it. An Enter pressed again that was refused
    /// leaves the message as it was, not taken with its Enter still to
    /// press: its text may be in the agent's input all the same (D448).
    pub fn refused(&mut self, id: u64) {
        let pressed = self
            .pending
            .iter_mut()
            .find(|pending| pending.id == id)
            .is_some_and(|pending| std::mem::take(&mut pending.pressed));
        self.mark(id, if pressed { Sending::NotTaken } else { Sending::Refused });
    }

    /// A refused message, or one not taken, the person put away or sent
    /// again as a new one.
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
    /// terminal meanwhile is not the message on its way. One said not
    /// taken is still in the agent's input, perhaps, and goes as a
    /// delivered one does when it comes after all (D448).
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
                    self.pending
                        .iter()
                        .position(|pending| matches!(pending.state, Sending::Delivered | Sending::NotTaken))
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

    /// The test's own clock: `seconds` after its start.
    fn at(seconds: u64) -> Instant {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *START.get_or_init(Instant::now) + Duration::from_secs(seconds)
    }

    fn states(store: &ChatStore) -> Vec<Sending> {
        store.pending().iter().map(|pending| pending.state).collect()
    }

    #[test]
    fn a_message_the_idle_agent_does_not_take_is_said_not_taken() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        store.agent(Some(AgentState::Present), at(0));
        let id = store.send("are you there".into());
        assert_eq!(store.deadline(), None, "nothing delivered, nothing due");
        store.delivered(id, at(2));
        assert_eq!(store.deadline(), Some(at(2) + TAKE_WITHIN), "counted from the delivery");
        assert!(!store.expire(at(16)));
        assert_eq!(states(&store), [Sending::Delivered]);
        let revision = store.revision();
        assert!(store.expire(at(17)));
        assert_eq!(states(&store), [Sending::NotTaken]);
        assert!(store.revision() > revision, "what is shown changed");
        assert_eq!(store.deadline(), None, "said once");
        assert!(!store.expire(at(100)));
    }

    #[test]
    fn the_clock_runs_only_while_the_agent_is_at_its_prompt() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        store.agent(Some(AgentState::Working), at(0));
        let id = store.send("after this turn".into());
        store.delivered(id, at(0));
        assert_eq!(store.deadline(), None, "a busy agent may hold it until its turn ends");
        assert!(!store.expire(at(60)));
        store.agent(Some(AgentState::Done), at(60));
        assert_eq!(store.deadline(), Some(at(60) + TAKE_WITHIN), "counted from the end of the turn");
        // Asked for a permission, then at its prompt again: the count starts
        // over; the same state said again starts nothing.
        store.agent(Some(AgentState::Waiting), at(70));
        assert!(!store.expire(at(80)));
        store.agent(Some(AgentState::Present), at(80));
        store.agent(Some(AgentState::Present), at(85));
        assert!(!store.expire(at(94)));
        assert!(store.expire(at(95)));
        // Known only by its process, or no agent at all: nothing is counted.
        let other = store.send("unknown".into());
        store.agent(Some(AgentState::Unknown), at(100));
        store.delivered(other, at(100));
        assert!(!store.expire(at(200)));
        store.agent(None, at(200));
        assert!(!store.expire(at(300)));
        assert_eq!(states(&store), [Sending::NotTaken, Sending::Delivered]);
    }

    #[test]
    fn a_message_not_taken_still_leaves_when_the_conversation_shows_it_late() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        store.agent(Some(AgentState::Present), at(0));
        let id = store.send("late".into());
        store.delivered(id, at(0));
        assert!(store.expire(at(15)));
        store.apply(false, 0, vec![user("late")], ChatLive::default());
        assert!(store.pending().is_empty());
        assert_eq!(store.take_settled(), [(id, 0)]);
        // Written down differently — a long paste — it is the oldest one on
        // its way, as a delivered one would be.
        let paste = store.send("a very long paste".into());
        store.delivered(paste, at(20));
        assert!(store.expire(at(35)));
        store.apply(false, 1, vec![user("[Pasted text #1 +40 lines]")], ChatLive::default());
        assert!(store.pending().is_empty());
    }

    #[test]
    fn a_message_not_taken_is_entered_first_and_typed_anew_only_after() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        store.agent(Some(AgentState::Done), at(0));
        let id = store.send("again".into());
        store.delivered(id, at(0));
        assert!(store.expire(at(15)));
        // Send again: an Enter on what the agent's input holds, the same
        // message on its way again, with a clock of its own.
        assert_eq!(store.again(id), Some(Again::Enter));
        assert_eq!(states(&store), [Sending::Out]);
        assert_eq!(store.again(id), None, "on its way, it is not sent again");
        store.delivered(id, at(20));
        assert_eq!(store.deadline(), Some(at(20) + TAKE_WITHIN));
        // Not taken after the Enter either: it is not in the input, and
        // goes anew — what the window and the phone do with the text.
        assert!(store.expire(at(35)));
        assert_eq!(store.again(id), Some(Again::Anew("again".into())));
        store.forget(id);
        let anew = store.send("again".into());
        store.delivered(anew, at(40));
        store.apply(false, 0, vec![user("again")], ChatLive::default());
        assert!(store.pending().is_empty());
        assert_eq!(store.take_settled(), [(anew, 0)]);
    }

    #[test]
    fn an_enter_refused_leaves_the_message_with_its_enter_still_to_press() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        store.agent(Some(AgentState::Present), at(0));
        let id = store.send("asking".into());
        store.delivered(id, at(0));
        assert!(store.expire(at(15)));
        assert_eq!(store.again(id), Some(Again::Enter));
        // The agent asks for a permission meanwhile: the daemon refuses the
        // Enter, and the text may still be in the agent's input.
        store.refused(id);
        assert_eq!(states(&store), [Sending::NotTaken]);
        assert_eq!(store.again(id), Some(Again::Enter), "the Enter is tried again, nothing is typed");
        // A message refused outright never reached the agent: typed anew.
        let refused = store.send("too soon".into());
        store.refused(refused);
        assert_eq!(store.again(refused), Some(Again::Anew("too soon".into())));
    }

    #[test]
    fn a_command_is_never_said_not_taken() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        store.agent(Some(AgentState::Done), at(0));
        let compact = store.send("/compact".into());
        let shell = store.send(" !cargo build".into());
        let message = store.send("and then this".into());
        for id in [compact, shell, message] {
            store.delivered(id, at(0));
        }
        assert_eq!(store.deadline(), Some(at(0) + TAKE_WITHIN), "only the message is due");
        assert!(store.expire(at(60)));
        assert_eq!(states(&store), [Sending::Delivered, Sending::Delivered, Sending::NotTaken]);
        assert_eq!(store.deadline(), None);
        store.apply(false, 0, vec![command("/compact")], ChatLive::default());
        assert_eq!(states(&store), [Sending::Delivered, Sending::NotTaken], "and it leaves once done");
    }

    #[test]
    fn nothing_is_counted_while_the_chat_cannot_hear() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        store.agent(Some(AgentState::Present), at(0));
        let id = store.send("over a bad link".into());
        store.delivered(id, at(0));
        // The link drops, or the chat is let go: no echo could come.
        store.agent(None, at(10));
        assert_eq!(store.deadline(), None);
        assert!(!store.expire(at(100)));
        // Heard from again: the count starts from zero.
        store.agent(Some(AgentState::Present), at(100));
        assert_eq!(store.deadline(), Some(at(100) + TAKE_WITHIN));
        assert!(!store.expire(at(114)));
        assert!(store.expire(at(115)));
    }

    #[test]
    fn a_command_sent_from_here_comes_back_as_a_command_and_takes_only_itself() {
        let mut store = ChatStore::default();
        store.apply(true, 0, vec![], ChatLive::default());
        let message = store.send("a long message".into());
        let compact = store.send("/compact".into());
        store.delivered(message, at(0));
        store.delivered(compact, at(0));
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
        store.delivered(id, at(0));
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
        store.delivered(first, at(0));
        store.delivered(second, at(0));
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
        store.delivered(other, at(0));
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
        store.delivered(id, at(0));
        store.reattached();
        store.apply(true, 0, vec![user("same")], ChatLive::default());
        assert_eq!(store.pending().len(), 1, "the old message again is not the new one");
        store.apply(false, 1, vec![user("same")], ChatLive::default());
        assert!(store.pending().is_empty());
    }
}
