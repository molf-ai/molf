//! The chat view of a Claude Code session (D200): what the daemon keeps of
//! the conversation, built from what molf's plugin inside the CLI reports,
//! and what the windows that show it have and have not been sent.
//!
//! Pure: no locks, no threads, no clock. `chat_link` serves the plugin and
//! holds the waits; the hub serves the windows. Both come here to change
//! anything, so the rules can be tested one report at a time.

use std::collections::VecDeque;

use molf_proto::{ChatAsk, ChatItem, ChatLine, ChatLive, LineMark, SessionId, Update};
use serde::Deserialize;
use serde_json::Value;

/// Items kept per run. A long run sheds its oldest rows in blocks, so the
/// numbering a window holds stays valid for what it still has.
const KEPT: usize = 2000;
const SHED: usize = 500;
/// How much of a tool's output a row carries.
const RESULT_CHARS: usize = 2000;
const SUMMARY_CHARS: usize = 160;
/// How long an answer being written may grow before its block arrives.
const STREAMING_CHARS: usize = 32_000;
/// Lines of a permission request's detail.
const DETAIL_LINES: usize = 40;

/// One row as the plugin sends it: the tool's input raw, for the daemon to
/// make a summary of.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reported {
    User {
        text: String,
    },
    Assistant {
        text: String,
    },
    Tool {
        id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    Result {
        id: String,
        text: String,
        #[serde(default)]
        error: bool,
    },
}

/// What the plugin said, one request each.
#[derive(Debug, Clone)]
pub enum Report {
    /// A run began: its model and, for a resumed conversation, what is
    /// already in it.
    Start {
        model: Option<String>,
        items: Vec<Reported>,
    },
    Items(Vec<Reported>),
    /// A piece of the answer being written.
    Delta(String),
    /// A turn began or ended.
    Turn,
    Status {
        model: Option<String>,
        mode: Option<String>,
    },
    Commands(Vec<molf_proto::ChatCommandInfo>),
    End,
}

/// Something for the plugin to do, handed out by its next poll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Order {
    Prompt(String),
    Command { command: &'static str, args: String },
    Interrupt,
}

/// A command of the window's as an order, if its argument is a word a slash
/// command takes: it goes into the agent as typed text, and nothing else
/// may ride along with it.
pub fn order_for(command: molf_proto::ChatCommand) -> Result<Order, molf_proto::CallError> {
    use molf_proto::ChatCommand;
    let word = |text: String| {
        let fits = !text.is_empty()
            && text.len() <= 64
            && text.chars().all(|c| c.is_ascii_alphanumeric() || "._-[]".contains(c));
        fits.then_some(text).ok_or_else(|| molf_proto::CallError::new(molf_proto::ErrorCode::Unsupported))
    };
    Ok(match command {
        ChatCommand::Model { name } => Order::Command { command: "model", args: word(name)? },
        ChatCommand::Effort { level } => Order::Command { command: "effort", args: word(level)? },
        ChatCommand::Interrupt => Order::Interrupt,
    })
}

impl Order {
    pub fn to_json(&self) -> String {
        let value = match self {
            Order::Prompt(text) => serde_json::json!({ "kind": "prompt", "text": text }),
            Order::Command { command, args } => {
                serde_json::json!({ "kind": "command", "command": command, "args": args })
            }
            Order::Interrupt => serde_json::json!({ "kind": "interrupt" }),
        };
        value.to_string()
    }
}

#[derive(Debug)]
struct Viewer {
    client: u64,
    /// The number of the first item this client has not been sent; `None`
    /// until it has been sent the conversation whole.
    sent: Option<u64>,
    commands_sent: bool,
}

#[derive(Debug, Default)]
pub struct Chat {
    /// The agent run the plugin reports for (`MOLF_AGENT_RUN`). Reports of
    /// another run are late ones of a run that is over.
    run: Option<String>,
    /// The number of `items[0]`.
    first: u64,
    items: Vec<ChatItem>,
    pub live: ChatLive,
    viewers: Vec<Viewer>,
    commands: Vec<molf_proto::ChatCommandInfo>,
    orders: VecDeque<Order>,
    /// The person's answer to the ask of this id.
    answer: Option<(String, bool)>,
}

impl Chat {
    pub fn run(&self) -> Option<&str> {
        self.run.as_deref()
    }

    pub fn is_run(&self, run: &str) -> bool {
        self.run.as_deref() == Some(run)
    }

    /// One report of the plugin's for `run`. Returns whether anything a
    /// window shows changed.
    pub fn report(&mut self, run: &str, report: Report) -> bool {
        if let Report::Start { model, items } = report {
            if !self.is_run(run) {
                // A new run is a new conversation, even in the same session.
                let viewers = std::mem::take(&mut self.viewers);
                *self = Chat {
                    run: Some(run.to_string()),
                    viewers: viewers.into_iter().map(|v| Viewer { sent: None, commands_sent: false, ..v }).collect(),
                    ..Chat::default()
                };
            }
            self.live.model = model.or(self.live.model.take());
            for item in items {
                self.push(item);
            }
            return true;
        }
        if !self.is_run(run) {
            return false;
        }
        match report {
            Report::Start { .. } => unreachable!("handled above"),
            Report::Items(items) => {
                for item in items {
                    self.push(item);
                }
            }
            Report::Delta(text) => {
                if self.live.streaming.len() + text.len() <= STREAMING_CHARS {
                    self.live.streaming.push_str(&text);
                }
            }
            Report::Turn => {
                // Either edge ends whatever was being written and whatever was
                // asked: a new turn starts clean, and a finished one has no
                // question left in it.
                self.live.streaming.clear();
                self.live.ask = None;
                self.answer = None;
            }
            Report::Status { model, mode } => {
                if model.is_some() {
                    self.live.model = model;
                }
                if mode.is_some() {
                    self.live.mode = mode;
                }
            }
            Report::Commands(commands) => {
                if commands == self.commands {
                    return false;
                }
                self.commands = commands;
                self.viewers.iter_mut().for_each(|viewer| viewer.commands_sent = false);
            }
            Report::End => {
                self.run = None;
                self.live.streaming.clear();
                self.live.ask = None;
                self.orders.clear();
            }
        }
        true
    }

    fn push(&mut self, reported: Reported) {
        let item = match reported {
            Reported::User { text } => ChatItem::User { text },
            Reported::Assistant { text } => {
                // The block that was being written is here whole.
                self.live.streaming.clear();
                ChatItem::Assistant { text }
            }
            Reported::Tool { id, name, input } => {
                let summary = summary(&name, &input);
                ChatItem::Tool { id, name, summary }
            }
            Reported::Result { id, text, error } => ChatItem::Result { id, text: cut(&text, RESULT_CHARS), error },
        };
        self.items.push(item);
        if self.items.len() > KEPT {
            self.items.drain(..SHED);
            self.first += SHED as u64;
        }
    }

    /// A permission request the plugin waits on. Returns whether it is new:
    /// the plugin asks again every half minute for the same one.
    pub fn ask(&mut self, id: &str, tool: &str, input: &Value) -> bool {
        if self.live.ask.as_ref().is_some_and(|ask| ask.id == id) {
            return false;
        }
        self.answer = None;
        self.live.ask = Some(ChatAsk {
            id: id.to_string(),
            tool: tool.to_string(),
            summary: summary(tool, input),
            detail: detail(tool, input),
        });
        true
    }

    /// The person's answer, if it is to the ask of `id`; the ask is then over.
    pub fn take_answer(&mut self, id: &str) -> Option<bool> {
        let (to, allow) = self.answer.take_if(|(to, _)| to == id)?;
        debug_assert_eq!(to, id);
        self.live.ask = None;
        Some(allow)
    }

    /// The ask of `id` is over without an answer from here.
    pub fn drop_ask(&mut self, id: &str) -> bool {
        if self.live.ask.as_ref().is_some_and(|ask| ask.id == id) {
            self.live.ask = None;
            return true;
        }
        false
    }

    pub fn is_asking(&self, id: &str) -> bool {
        self.live.ask.as_ref().is_some_and(|ask| ask.id == id)
    }

    pub fn answer(&mut self, id: &str, allow: bool) -> bool {
        if !self.is_asking(id) {
            return false;
        }
        self.answer = Some((id.to_string(), allow));
        true
    }

    pub fn order(&mut self, order: Order) {
        self.orders.push_back(order);
    }

    pub fn next_order(&mut self) -> Option<Order> {
        self.orders.pop_front()
    }

    pub fn has_viewers(&self) -> bool {
        !self.viewers.is_empty()
    }

    pub fn add_viewer(&mut self, client: u64) {
        self.viewers.retain(|v| v.client != client);
        self.viewers.push(Viewer { client, sent: None, commands_sent: false });
    }

    pub fn remove_viewer(&mut self, client: u64) -> bool {
        let before = self.viewers.len();
        self.viewers.retain(|v| v.client != client);
        self.viewers.len() != before
    }

    /// What each viewer has not been sent yet, and the live part whole.
    pub fn updates(&mut self, session: SessionId) -> Vec<(u64, Update)> {
        let end = self.first + self.items.len() as u64;
        let (first, items, live, commands) = (self.first, &self.items, &self.live, &self.commands);
        self.viewers
            .iter_mut()
            .map(|viewer| {
                // A viewer whose next item was shed starts over too.
                let from = viewer.sent.filter(|&sent| sent >= first);
                viewer.sent = Some(end);
                let unsent = !std::mem::replace(&mut viewer.commands_sent, true);
                let update = Update::Chat {
                    session,
                    reset: from.is_none(),
                    first: from.unwrap_or(first),
                    items: items[(from.unwrap_or(first) - first) as usize..].to_vec(),
                    live: live.clone(),
                    commands: unsent.then(|| commands.clone()),
                };
                (viewer.client, update)
            })
            .collect()
    }
}

/// The one line of a tool call worth showing. Data the agent chose, shown as
/// such: a command, a path, a pattern.
fn summary(tool: &str, input: &Value) -> String {
    let field = |name: &str| input.get(name).and_then(Value::as_str);
    let line = match tool {
        "Bash" => field("command"),
        "Read" | "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => field("file_path").or(field("notebook_path")),
        "Grep" | "Glob" => field("pattern"),
        "WebFetch" => field("url"),
        "WebSearch" => field("query"),
        "Agent" | "Task" => field("description"),
        _ => None,
    }
    .map(str::to_string)
    .or_else(|| input.as_object()?.values().find_map(Value::as_str).map(str::to_string))
    .unwrap_or_default();
    cut(line.lines().next().unwrap_or_default(), SUMMARY_CHARS)
}

/// What a permission request would do, line by line.
fn detail(tool: &str, input: &Value) -> Vec<ChatLine> {
    let field = |name: &str| input.get(name).and_then(Value::as_str);
    let lines = |text: &str, mark| {
        text.lines().take(DETAIL_LINES).map(|line| ChatLine { mark, text: line.to_string() }).collect::<Vec<_>>()
    };
    match tool {
        "Edit" => {
            let mut out = lines(field("old_string").unwrap_or_default(), LineMark::Removed);
            out.extend(lines(field("new_string").unwrap_or_default(), LineMark::Added));
            out
        }
        "MultiEdit" => input
            .get("edits")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|edit| {
                let mut out =
                    lines(edit.get("old_string").and_then(Value::as_str).unwrap_or_default(), LineMark::Removed);
                out.extend(lines(edit.get("new_string").and_then(Value::as_str).unwrap_or_default(), LineMark::Added));
                out
            })
            .take(DETAIL_LINES * 2)
            .collect(),
        "Write" => lines(field("content").unwrap_or_default(), LineMark::Added),
        "Bash" => lines(field("command").unwrap_or_default(), LineMark::Context),
        _ => lines(&serde_json::to_string_pretty(input).unwrap_or_default(), LineMark::Context),
    }
}

fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const S: SessionId = SessionId(7);

    fn started(run: &str) -> Chat {
        let mut chat = Chat::default();
        chat.report(run, Report::Start { model: Some("claude-haiku".into()), items: vec![] });
        chat
    }

    fn user(text: &str) -> Reported {
        Reported::User { text: text.into() }
    }

    fn sent(update: &Update) -> (bool, u64, usize) {
        let Update::Chat { reset, first, items, .. } = update else { panic!("{update:?}") };
        (*reset, *first, items.len())
    }

    #[test]
    fn a_viewer_gets_everything_once_and_then_only_what_is_new() {
        let mut chat = started("r1");
        chat.report("r1", Report::Items(vec![user("one"), user("two")]));
        chat.add_viewer(1);
        let updates = chat.updates(S);
        assert_eq!(sent(&updates[0].1), (true, 0, 2));
        chat.report("r1", Report::Items(vec![user("three")]));
        assert_eq!(sent(&chat.updates(S)[0].1), (false, 2, 1));
        assert_eq!(sent(&chat.updates(S)[0].1), (false, 3, 0));
    }

    #[test]
    fn a_late_report_of_an_ended_run_changes_nothing() {
        let mut chat = started("r2");
        chat.report("r2", Report::Items(vec![user("new")]));
        assert!(!chat.report("r1", Report::Items(vec![user("old")])));
        assert!(!chat.report("r1", Report::Delta("x".into())));
        assert_eq!(chat.items, vec![ChatItem::User { text: "new".into() }]);
    }

    #[test]
    fn a_new_run_starts_the_conversation_over_for_everyone_watching() {
        let mut chat = started("r1");
        chat.report("r1", Report::Items(vec![user("a")]));
        chat.add_viewer(1);
        chat.updates(S);
        chat.order(Order::Prompt("left over".into()));
        chat.report("r2", Report::Start { model: None, items: vec![user("resumed")] });
        let updates = chat.updates(S);
        assert_eq!(sent(&updates[0].1), (true, 0, 1));
        assert_eq!(chat.next_order(), None, "an order for the old run is not carried into the new one");
        assert_eq!(chat.live.model, None);
    }

    #[test]
    fn the_answer_being_written_grows_and_ends_with_its_block() {
        let mut chat = started("r1");
        chat.report("r1", Report::Delta("Fix".into()));
        chat.report("r1", Report::Delta("ed.".into()));
        assert_eq!(chat.live.streaming, "Fixed.");
        chat.report("r1", Report::Items(vec![Reported::Assistant { text: "Fixed.".into() }]));
        assert_eq!(chat.live.streaming, "");
    }

    #[test]
    fn a_tool_is_one_line_and_its_output_is_cut() {
        let mut chat = started("r1");
        chat.report(
            "r1",
            Report::Items(vec![
                Reported::Tool {
                    id: "t".into(),
                    name: "Bash".into(),
                    input: json!({ "command": "cargo test\n--all", "description": "Run" }),
                },
                Reported::Tool { id: "u".into(), name: "mcp__x__y".into(), input: json!({ "n": 1, "q": "first" }) },
                Reported::Result { id: "t".into(), text: "x".repeat(RESULT_CHARS + 10), error: true },
            ]),
        );
        assert_eq!(chat.items[0], ChatItem::Tool { id: "t".into(), name: "Bash".into(), summary: "cargo test".into() });
        assert_eq!(chat.items[1], ChatItem::Tool { id: "u".into(), name: "mcp__x__y".into(), summary: "first".into() });
        let ChatItem::Result { text, error, .. } = &chat.items[2] else { panic!() };
        assert!(error);
        assert_eq!(text.chars().count(), RESULT_CHARS + 1);
    }

    #[test]
    fn an_ask_is_shown_once_answered_once_and_ended_by_the_turn() {
        let mut chat = started("r1");
        let edit = json!({ "file_path": "/a.rs", "old_string": "x\ny", "new_string": "z" });
        assert!(chat.ask("t1", "Edit", &edit));
        assert!(!chat.ask("t1", "Edit", &edit), "asking again for the same call is the same question");
        let ask = chat.live.ask.clone().unwrap();
        assert_eq!(ask.summary, "/a.rs");
        let marks: Vec<_> = ask.detail.iter().map(|line| line.mark).collect();
        assert_eq!(marks, [LineMark::Removed, LineMark::Removed, LineMark::Added]);
        assert!(!chat.answer("other", true), "an answer to a question not asked is no answer");
        assert!(chat.answer("t1", false));
        assert_eq!(chat.take_answer("t1"), Some(false));
        assert_eq!(chat.live.ask, None);
        chat.ask("t2", "Bash", &json!({ "command": "rm -rf target" }));
        chat.report("r1", Report::Turn);
        assert_eq!(chat.live.ask, None);
    }

    #[test]
    fn a_long_run_sheds_its_oldest_rows_and_a_viewer_behind_them_starts_over() {
        let mut chat = started("r1");
        chat.add_viewer(1);
        chat.updates(S);
        chat.report("r1", Report::Items((0..KEPT + 1).map(|i| user(&i.to_string())).collect()));
        assert_eq!(chat.first, SHED as u64);
        assert_eq!(sent(&chat.updates(S)[0].1), (true, SHED as u64, KEPT + 1 - SHED));
    }

    #[test]
    fn orders_leave_in_the_order_they_came() {
        let mut chat = started("r1");
        chat.order(Order::Prompt("one".into()));
        chat.order(Order::Command { command: "model", args: "haiku".into() });
        let next = |chat: &mut Chat| serde_json::from_str::<Value>(&chat.next_order().unwrap().to_json()).unwrap();
        assert_eq!(next(&mut chat), json!({ "kind": "prompt", "text": "one" }));
        assert_eq!(next(&mut chat), json!({ "kind": "command", "command": "model", "args": "haiku" }));
        assert_eq!(chat.next_order(), None);
    }
}
