//! An agent's conversation as a chat (D292): what the daemon keeps of it,
//! read from the agent's own transcript, and what each client showing it
//! has and has not been sent.
//!
//! Pure: no locks, no threads, no files. `tail` reads the transcript and
//! hands its bytes in; the hub holds one of these per session, and asks it
//! what to send. So the rules can be tested one line at a time.

pub mod tail;
pub mod transcript;

use std::{collections::HashSet, path::PathBuf};

use molf_proto::{ChatAsk, ChatItem, ChatLive, SessionId, Update, WirePath};

/// Items kept per conversation. A long one sheds its oldest rows in blocks,
/// so the numbering a client holds stays valid for what it still has.
const KEPT: usize = 2000;
const SHED: usize = 500;
/// Record ids remembered against reading a line twice; beyond this the
/// memory is let go, as a resumed copy repeats only its own beginning.
const SEEN: usize = 50_000;
/// How much of a transcript is read when it is first shown: its end. A
/// conversation of days is tens of megabytes, and a chat shows its last few
/// hundred rows.
pub const FIRST_READ: u64 = 8 * 1024 * 1024;

/// Where a run keeps its conversation, as its agent said (`Signal::Conversation`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub transcript: PathBuf,
}

#[derive(Debug)]
struct Viewer {
    client: u64,
    /// The number of the first item this client has not been sent; `None`
    /// until it has been sent the conversation whole.
    sent: Option<u64>,
    /// The version of the live part it was last sent.
    live: u64,
}

#[derive(Debug, Default)]
pub struct Chat {
    conversation: Option<Conversation>,
    /// Where the next read of the transcript starts; `None` before the
    /// first one, which reads its end only.
    offset: Option<u64>,
    /// The file what is held was read from.
    read_path: Option<PathBuf>,
    /// The end of a line not written whole yet.
    partial: Vec<u8>,
    /// The first read began inside a line: what comes before the first line
    /// break is the tail of a line that was not read.
    skip_to_line: bool,
    seen: HashSet<String>,
    /// The number of `items[0]`.
    first: u64,
    items: Vec<ChatItem>,
    live: ChatLive,
    /// Moves with every change of `live`.
    live_version: u64,
    viewers: Vec<Viewer>,
}

/// What the tail is to read next: the file, and from where — `None` for its
/// first read, which takes the end.
pub struct ReadFrom {
    pub transcript: PathBuf,
    pub offset: Option<u64>,
}

impl Chat {
    #[cfg(test)]
    pub fn conversation(&self) -> Option<&Conversation> {
        self.conversation.as_ref()
    }

    /// The run's conversation, as its agent said it. Another one — `/clear`,
    /// `/resume`, a new run — starts the chat over for everyone watching;
    /// none at all (the agent ended) keeps what was read, to be read on,
    /// and stops reading. Returns whether the chat started over.
    pub fn set_conversation(&mut self, conversation: Option<Conversation>) -> bool {
        let Some(conversation) = conversation else {
            self.conversation = None;
            return false;
        };
        if self.conversation.as_ref() == Some(&conversation) {
            return false;
        }
        // The same transcript under the same id is no news; one we read
        // before and stopped (the agent ended, then was resumed into it) is
        // read on from where reading stopped.
        let known = self.read_path.as_ref() == Some(&conversation.transcript);
        let transcript = Some(WirePath::from(conversation.transcript.as_path()));
        self.conversation = Some(conversation);
        if known {
            return false;
        }
        let viewers = std::mem::take(&mut self.viewers);
        let live = std::mem::take(&mut self.live);
        *self = Chat {
            conversation: self.conversation.take(),
            viewers: viewers.into_iter().map(|v| Viewer { sent: None, ..v }).collect(),
            // The question and the effort are the run's, not the
            // conversation's: `/clear` keeps both.
            live: ChatLive { ask: live.ask, effort: live.effort, transcript, ..ChatLive::default() },
            live_version: self.live_version + 1,
            ..Chat::default()
        };
        true
    }

    /// The effort the run's hooks said last (D362). Returns whether it
    /// changed. None — no hook has said it, or the run ended — keeps the
    /// last one known: a chat read after the agent left still says what it
    /// ran at.
    pub fn set_effort(&mut self, effort: Option<String>) -> bool {
        if effort.is_none() || effort == self.live.effort {
            return false;
        }
        self.live.effort = effort;
        self.live_version += 1;
        true
    }

    /// What to read next, while somebody watches and a transcript is known.
    pub fn read_from(&self) -> Option<ReadFrom> {
        if self.viewers.is_empty() {
            return None;
        }
        let conversation = self.conversation.as_ref()?;
        Some(ReadFrom { transcript: conversation.transcript.clone(), offset: self.offset })
    }

    /// The file is shorter than what was read of it: written anew. Read
    /// again from its start, for everyone.
    pub fn restart(&mut self) {
        let conversation = self.conversation.take();
        let viewers = std::mem::take(&mut self.viewers);
        let live = std::mem::take(&mut self.live);
        *self = Chat {
            conversation,
            viewers: viewers.into_iter().map(|v| Viewer { sent: None, ..v }).collect(),
            live,
            live_version: self.live_version + 1,
            ..Chat::default()
        };
        self.offset = Some(0);
    }

    /// Bytes of `transcript` read from `at`. Ignored unless they are the
    /// bytes asked for: the conversation may have changed while the file was
    /// being read. Returns whether anything a client shows changed.
    pub fn take(&mut self, transcript: &std::path::Path, at: u64, bytes: &[u8]) -> bool {
        let Some(conversation) = &self.conversation else { return false };
        if conversation.transcript != transcript {
            return false;
        }
        match self.offset {
            Some(offset) if offset != at => return false,
            // The first read starts where the tail chose; inside a line
            // unless at the very start.
            None => self.skip_to_line = at > 0,
            Some(_) => {}
        }
        self.read_path = Some(transcript.to_path_buf());
        self.offset = Some(at + bytes.len() as u64);
        let mut bytes = bytes;
        if self.skip_to_line {
            match bytes.iter().position(|&b| b == b'\n') {
                Some(end) => {
                    bytes = &bytes[end + 1..];
                    self.skip_to_line = false;
                }
                None => return false,
            }
        }
        self.partial.extend_from_slice(bytes);
        let Some(last) = self.partial.iter().rposition(|&b| b == b'\n') else { return false };
        let whole: Vec<u8> = self.partial.drain(..=last).collect();
        let mut changed = false;
        for line in whole.split(|&b| b == b'\n') {
            let Ok(line) = std::str::from_utf8(line) else { continue };
            if line.trim().is_empty() {
                continue;
            }
            changed |= self.line(transcript::read(line));
        }
        changed
    }

    fn line(&mut self, line: transcript::Line) -> bool {
        if let Some(uuid) = line.uuid {
            if self.seen.len() >= SEEN {
                self.seen.clear();
            }
            if !self.seen.insert(uuid) {
                return false;
            }
        }
        let mut changed = false;
        if line.model.is_some() && line.model != self.live.model {
            self.live.model = line.model;
            // An answer names its model without a product name: the name
            // known is another model's now.
            self.live.model_name = line.model_name;
            self.live_version += 1;
            changed = true;
        } else if line.model_name.is_some() && line.model_name != self.live.model_name {
            self.live.model_name = line.model_name;
            self.live_version += 1;
            changed = true;
        }
        if line.mode.is_some() && line.mode != self.live.mode {
            self.live.mode = line.mode;
            self.live_version += 1;
            changed = true;
        }
        for item in line.items {
            self.push(item);
            changed = true;
        }
        changed
    }

    fn push(&mut self, item: ChatItem) {
        self.items.push(item);
        if self.items.len() > KEPT {
            self.items.drain(..SHED);
            self.first += SHED as u64;
        }
    }

    /// The question the agent waits on, or none. Returns whether it changed.
    pub fn set_ask(&mut self, ask: Option<ChatAsk>) -> bool {
        if self.live.ask == ask {
            return false;
        }
        self.live.ask = ask;
        self.live_version += 1;
        true
    }

    pub fn ask(&self) -> Option<&ChatAsk> {
        self.live.ask.as_ref()
    }

    pub fn has_viewers(&self) -> bool {
        !self.viewers.is_empty()
    }

    pub fn add_viewer(&mut self, client: u64) {
        self.viewers.retain(|v| v.client != client);
        self.viewers.push(Viewer { client, sent: None, live: 0 });
    }

    pub fn remove_viewer(&mut self, client: u64) -> bool {
        let before = self.viewers.len();
        self.viewers.retain(|v| v.client != client);
        self.viewers.len() != before
    }

    /// What each viewer has not been sent yet, with the live part whole;
    /// nothing for a viewer that has it all.
    pub fn updates(&mut self, session: SessionId) -> Vec<(u64, Update)> {
        let end = self.first + self.items.len() as u64;
        let (first, items, live, version) = (self.first, &self.items, &self.live, self.live_version);
        self.viewers
            .iter_mut()
            .filter_map(|viewer| {
                // A viewer whose next item was shed starts over too.
                let from = viewer.sent.filter(|&sent| sent >= first);
                if from == Some(end) && viewer.live == version {
                    return None;
                }
                viewer.sent = Some(end);
                viewer.live = version;
                let start = from.unwrap_or(first);
                let update = Update::Chat {
                    session,
                    reset: from.is_none(),
                    first: start,
                    items: items[(start - first) as usize..].to_vec(),
                    live: live.clone(),
                };
                Some((viewer.client, update))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
