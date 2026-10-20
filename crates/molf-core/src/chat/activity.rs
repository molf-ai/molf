//! Quiet tool activity between messages (D456). Results belong to their
//! calls even when they arrive after text; they never split a group.

use std::{collections::HashMap, ops::Range};

use molf_proto::ChatItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Commands,
    Reads,
    Edits,
    Searches,
    Agents,
    Web,
    Other,
}

impl ToolKind {
    pub const ALL: [Self; 7] =
        [Self::Commands, Self::Reads, Self::Edits, Self::Searches, Self::Agents, Self::Web, Self::Other];

    pub fn of(name: &str) -> Self {
        match name {
            "Bash" => Self::Commands,
            "Read" => Self::Reads,
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => Self::Edits,
            "Grep" | "Glob" => Self::Searches,
            "Task" | "Agent" => Self::Agents,
            "WebFetch" | "WebSearch" => Self::Web,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityGroup {
    /// The first item's absolute number: stable while a group grows.
    pub number: u64,
    /// Indices into the store; includes results, which have no row of their own.
    pub items: Range<usize>,
    pub counts: [u32; 7],
    pub failed: u32,
    /// The last call of the trailing group, only while it has no result.
    /// A client also checks the agent's Working state before animating it.
    pub current: Option<usize>,
}

impl ActivityGroup {
    pub fn count(&self, kind: ToolKind) -> u32 {
        self.counts[kind as usize]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Item(usize),
    Group(ActivityGroup),
}

#[derive(Debug, Default)]
pub struct Activity {
    pub entries: Vec<Entry>,
    results: HashMap<String, usize>,
}

impl Activity {
    pub(super) fn of(items: &[ChatItem], first: u64) -> Self {
        let results: HashMap<String, usize> = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| match item {
                ChatItem::Result { id, .. } => Some((id.clone(), i)),
                _ => None,
            })
            .collect();
        let mut entries = Vec::new();
        for (i, item) in items.iter().enumerate() {
            match item {
                ChatItem::Tool { .. } | ChatItem::Thinking { .. } => {
                    if !matches!(entries.last(), Some(Entry::Group(_))) {
                        entries.push(Entry::Group(ActivityGroup {
                            number: first + i as u64,
                            items: i..i,
                            counts: [0; 7],
                            failed: 0,
                            current: None,
                        }));
                    }
                    let Some(Entry::Group(group)) = entries.last_mut() else { unreachable!() };
                    group.items.end = i + 1;
                    if let ChatItem::Tool { id, name, .. } = item {
                        group.counts[ToolKind::of(name) as usize] += 1;
                        let result = results.get(id).map(|index| &items[*index]);
                        group.failed += u32::from(matches!(result, Some(ChatItem::Result { error: true, .. })));
                        group.current = result.is_none().then_some(i);
                    }
                }
                ChatItem::Result { .. } => {}
                _ => {
                    // An old unfinished call must not spin during a later turn.
                    if let Some(Entry::Group(group)) = entries.last_mut() {
                        group.current = None;
                    }
                    entries.push(Entry::Item(i));
                }
            }
        }
        Self { entries, results }
    }

    pub fn result<'a>(&self, items: &'a [ChatItem], id: &str) -> Option<(&'a str, bool)> {
        match items.get(*self.results.get(id)?)? {
            ChatItem::Result { text, error, .. } => Some((text, *error)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{Applied, ChatStore};
    use molf_proto::{ChatLive, NoteKind};

    fn tool(id: &str, name: &str) -> ChatItem {
        ChatItem::Tool { id: id.into(), name: name.into(), summary: "step".into(), detail: vec![] }
    }

    fn thought() -> ChatItem {
        ChatItem::Thinking { text: "considering".into() }
    }

    fn group(entry: &Entry) -> &ActivityGroup {
        let Entry::Group(group) = entry else { panic!("expected an activity group") };
        group
    }

    #[test]
    fn texts_users_and_notes_split_groups_but_results_and_thinking_do_not() {
        let items = vec![
            thought(),
            tool("a", "Bash"),
            ChatItem::Result { id: "a".into(), text: "ok".into(), error: false },
            thought(),
            tool("b", "Read"),
            ChatItem::Assistant { text: "answer".into() },
            tool("c", "Edit"),
            ChatItem::User { text: "next".into(), images: 0 },
            thought(),
            ChatItem::Note { note: NoteKind::Interrupted, text: String::new(), detail: String::new() },
            tool("d", "Bash"),
        ];
        let activity = Activity::of(&items, 50);
        assert_eq!(activity.entries.len(), 7);
        let first = group(&activity.entries[0]);
        assert_eq!((first.number, first.items.clone(), first.counts), (50, 0..5, [1, 1, 0, 0, 0, 0, 0]));
        assert_eq!(first.current, None);
        assert_eq!(group(&activity.entries[4]).counts, [0; 7], "thoughts alone stay accessible, uncounted");
        assert_eq!(group(&activity.entries[6]).current, Some(10));
    }

    #[test]
    fn counts_every_kind_and_failed_calls_once_even_with_late_results() {
        let names =
            ["Bash", "Read", "Edit", "Write", "Grep", "Glob", "Task", "Agent", "WebFetch", "WebSearch", "mcp__custom"];
        let mut items: Vec<_> = names.iter().enumerate().map(|(i, name)| tool(&i.to_string(), name)).collect();
        items.push(ChatItem::Assistant { text: "done".into() });
        items.extend([
            ChatItem::Result { id: "0".into(), text: "failed".into(), error: true },
            ChatItem::Result { id: "0".into(), text: "failed again".into(), error: true },
            ChatItem::Result { id: "absent".into(), text: "orphan".into(), error: true },
        ]);
        let activity = Activity::of(&items, 0);
        let group = group(&activity.entries[0]);
        assert_eq!(group.counts, [1, 1, 2, 2, 2, 2, 1]);
        assert_eq!(group.failed, 1);
        assert_eq!(activity.entries.len(), 2);
        assert_eq!(activity.result(&items, "0"), Some(("failed again", true)));
    }

    #[test]
    fn updates_keep_identity_refresh_results_and_handle_truncation_and_reset() {
        let mut store = ChatStore::default();
        store.apply(true, 20, vec![thought(), tool("a", "Bash")], ChatLive::default());
        assert_eq!(group(&store.activity().entries[0]).current, Some(1));
        store.apply(false, 22, vec![tool("b", "Read")], ChatLive::default());
        assert_eq!(group(&store.activity().entries[0]).number, 20);
        assert_eq!(group(&store.activity().entries[0]).current, Some(2));
        store.apply(
            false,
            23,
            vec![ChatItem::Result { id: "b".into(), text: "error".into(), error: true }],
            ChatLive::default(),
        );
        assert_eq!(group(&store.activity().entries[0]).current, None);
        assert_eq!(group(&store.activity().entries[0]).failed, 1);
        assert_eq!(store.apply(false, 21, vec![], ChatLive::default()), Applied::Taken { changed: true });
        assert_eq!(group(&store.activity().entries[0]).counts, [0; 7]);
        store.apply(true, 500, vec![tool("new", "Edit")], ChatLive::default());
        assert_eq!(group(&store.activity().entries[0]).number, 500);
        assert_eq!(store.apply(false, 900, vec![], ChatLive::default()), Applied::Gap);
        assert_eq!(group(&store.activity().entries[0]).number, 500);
    }
}
