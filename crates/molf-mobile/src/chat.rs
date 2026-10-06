use std::collections::HashMap;

use molf_proto::{ChatCommandInfo, ChatItem, ChatLive, LineMark};

use crate::types::{ChatCommandRow, ChatDiffLine, ChatEntry, ChatQuestion, ChatSnapshot, DiffMark};

const KEPT: usize = 2000;
const SHOWN: usize = 400;

#[derive(Debug, Default)]
pub struct Conversation {
    first: u64,
    items: Vec<ChatItem>,
    live: ChatLive,
    commands: Vec<ChatCommandInfo>,
}

impl Conversation {
    pub fn learn_commands(&mut self, commands: Option<Vec<ChatCommandInfo>>) {
        if let Some(commands) = commands {
            self.commands = commands;
        }
    }

    pub fn commands(&self) -> Vec<ChatCommandRow> {
        self.commands
            .iter()
            .map(|command| ChatCommandRow { name: command.name.clone(), description: command.description.clone() })
            .collect()
    }

    pub fn apply(&mut self, reset: bool, first: u64, items: Vec<ChatItem>, live: ChatLive) -> bool {
        let end = self.first + self.items.len() as u64;
        if reset {
            self.first = first;
            self.items = items;
        } else if (self.first..=end).contains(&first) {
            self.items.truncate((first - self.first) as usize);
            self.items.extend(items);
        } else {
            return false;
        }
        let shed = self.items.len().saturating_sub(KEPT);
        self.items.drain(..shed);
        self.first += shed as u64;
        self.live = live;
        true
    }

    pub fn snapshot(&self) -> ChatSnapshot {
        let mut entries: Vec<ChatEntry> = Vec::new();
        let mut tools: HashMap<&str, usize> = HashMap::new();
        for (number, item) in (self.first..).zip(&self.items) {
            match item {
                ChatItem::User { text } => entries.push(ChatEntry::User { number, text: text.clone() }),
                ChatItem::Assistant { text } => entries.push(ChatEntry::Assistant { number, text: text.clone() }),
                ChatItem::Tool { id, name, summary } => {
                    tools.insert(id, entries.len());
                    entries.push(ChatEntry::Tool {
                        number,
                        name: name.clone(),
                        summary: summary.clone(),
                        output: None,
                        failed: false,
                    });
                }
                ChatItem::Result { id, text, error } => {
                    if let Some(ChatEntry::Tool { output, failed, .. }) =
                        tools.get(id.as_str()).and_then(|&at| entries.get_mut(at))
                    {
                        *output = Some(text.clone());
                        *failed = *error;
                    }
                }
            }
        }
        let shown = entries.len().saturating_sub(SHOWN);
        entries.drain(..shown);
        ChatSnapshot {
            entries,
            streaming: self.live.streaming.clone(),
            question: self.live.ask.as_ref().map(|ask| ChatQuestion {
                id: ask.id.clone(),
                tool: ask.tool.clone(),
                summary: ask.summary.clone(),
                detail: ask
                    .detail
                    .iter()
                    .map(|line| ChatDiffLine {
                        mark: match line.mark {
                            LineMark::Context => DiffMark::Context,
                            LineMark::Added => DiffMark::Added,
                            LineMark::Removed => DiffMark::Removed,
                        },
                        text: line.text.clone(),
                    })
                    .collect(),
            }),
            model: self.live.model.clone(),
            mode: self.live.mode.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str) -> ChatItem {
        ChatItem::User { text: text.into() }
    }

    fn texts(conversation: &Conversation) -> Vec<(u64, String)> {
        conversation
            .snapshot()
            .entries
            .into_iter()
            .map(|entry| match entry {
                ChatEntry::User { number, text } | ChatEntry::Assistant { number, text } => (number, text),
                ChatEntry::Tool { number, summary, .. } => (number, summary),
            })
            .collect()
    }

    #[test]
    fn items_follow_from_where_they_were_numbered_and_a_gap_asks_for_the_whole() {
        let mut conversation = Conversation::default();
        assert!(conversation.apply(true, 5, vec![user("a"), user("b")], ChatLive::default()));
        assert!(conversation.apply(false, 7, vec![user("c")], ChatLive::default()));
        assert!(conversation.apply(false, 6, vec![user("b2")], ChatLive::default()));
        assert_eq!(texts(&conversation), [(5, "a".to_string()), (6, "b2".to_string())]);
        assert!(!conversation.apply(false, 9, vec![user("lost")], ChatLive::default()));
        assert_eq!(texts(&conversation).len(), 2);
    }

    #[test]
    fn a_result_lands_in_its_tool_and_one_without_a_tool_is_dropped() {
        let mut conversation = Conversation::default();
        let items = vec![
            ChatItem::Result { id: "gone".into(), text: "orphan".into(), error: false },
            ChatItem::Tool { id: "t1".into(), name: "Bash".into(), summary: "cargo test".into() },
            ChatItem::Assistant { text: "running".into() },
            ChatItem::Result { id: "t1".into(), text: "1 failed".into(), error: true },
        ];
        conversation.apply(true, 0, items, ChatLive::default());
        let entries = conversation.snapshot().entries;
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            ChatEntry::Tool {
                number: 1,
                name: "Bash".into(),
                summary: "cargo test".into(),
                output: Some("1 failed".into()),
                failed: true,
            }
        );
    }

    #[test]
    fn the_copy_and_the_picture_stay_bounded() {
        let mut conversation = Conversation::default();
        let many: Vec<ChatItem> = (0..KEPT + 10).map(|i| user(&i.to_string())).collect();
        conversation.apply(true, 0, many, ChatLive::default());
        assert_eq!(conversation.first, 10);
        assert!(conversation.apply(false, (KEPT + 10) as u64, vec![user("next")], ChatLive::default()));
        let shown = texts(&conversation);
        assert_eq!(shown.len(), SHOWN);
        assert_eq!(shown.last().unwrap(), &((KEPT + 10) as u64, "next".to_string()));
    }
}
