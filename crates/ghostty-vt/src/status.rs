//! What a program says about itself through the Program Status Protocol
//! (OSC 7501), and where a shell prompt begins (OSC 133 A).
//!
//! The engine parses both and answers the protocol's query; a report that
//! breaks the protocol never gets here.
//!
//! The protocol: <https://superlogical.com/rex/docs/build/program-status>.
//! Claude Code reports through it once the terminal answers its query; Codex
//! reports unasked. A program inside tmux is heard when tmux's
//! `allow-passthrough` lets it.

use std::{ffi::c_void, os::raw::c_int};

use crate::{BorrowedString, Terminal, bytes, hooks};

/// One report of a program about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramStatus {
    /// The record's path; `None` is the root record, the program itself.
    pub id: Option<String>,
    pub state: StatusState,
    /// What a blocked program needs, when it said.
    pub kind: Option<StatusKind>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
    /// The record is gone, and those under it; also said of the root when
    /// the terminal is reset.
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Permission,
    Question,
    Auth,
}

// GhosttyProgramStatusState
const STATE_IDLE: c_int = 0;
const STATE_WORKING: c_int = 1;
const STATE_DONE: c_int = 2;
const STATE_BLOCKED: c_int = 3;
const STATE_ERROR: c_int = 4;
const STATE_CLEAR: c_int = 5;

// GhosttyProgramStatusKind
const KIND_PERMISSION: c_int = 1;
const KIND_QUESTION: c_int = 2;
const KIND_AUTH: c_int = 3;

// GhosttySemanticPromptKind, GhosttySemanticPromptPromptKind
const PROMPT_START: c_int = 1;
const PROMPT_PRIMARY: c_int = 0;

/// `GhosttyTerminalProgramStatus`, a frozen layout.
#[repr(C)]
pub(crate) struct Report {
    state: c_int,
    kind: c_int,
    progress: i8,
    id: BorrowedString,
    app: BorrowedString,
    title: BorrowedString,
    message: BorrowedString,
}

/// `GhosttyTerminalSemanticPrompt`, a frozen layout.
#[repr(C)]
pub(crate) struct SemanticPrompt {
    kind: c_int,
    prompt_kind: c_int,
    has_exit_code: bool,
    exit_code: i32,
    command: BorrowedString,
    error: BorrowedString,
}

pub(crate) unsafe extern "C" fn hook_status(_: Terminal, userdata: *mut c_void, report: *const Report) {
    let (Some(hooks), Some(report)) = (unsafe { hooks(userdata) }, unsafe { report.as_ref() }) else { return };
    let state = match report.state {
        STATE_IDLE => StatusState::Idle,
        STATE_WORKING => StatusState::Working,
        STATE_DONE => StatusState::Done,
        STATE_BLOCKED => StatusState::Blocked,
        STATE_ERROR => StatusState::Error,
        STATE_CLEAR => StatusState::Clear,
        _ => return,
    };
    let kind = match report.kind {
        KIND_PERMISSION => Some(StatusKind::Permission),
        KIND_QUESTION => Some(StatusKind::Question),
        KIND_AUTH => Some(StatusKind::Auth),
        _ => None,
    };
    hooks.program_status(ProgramStatus {
        id: text(&report.id),
        state,
        kind,
        app: text(&report.app),
        title: text(&report.title),
        msg: text(&report.message),
    });
}

pub(crate) unsafe extern "C" fn hook_prompt(_: Terminal, userdata: *mut c_void, prompt: *const SemanticPrompt) {
    let (Some(hooks), Some(prompt)) = (unsafe { hooks(userdata) }, unsafe { prompt.as_ref() }) else { return };
    if prompt.kind == PROMPT_START && prompt.prompt_kind == PROMPT_PRIMARY {
        hooks.prompt_started();
    }
}

/// What the program sent, `None` when it sent nothing. The engine lets no
/// control character through; invisible formatting is dropped here, so a
/// message cannot reorder what a person reads around it.
fn text(sent: &BorrowedString) -> Option<String> {
    let sent = String::from_utf8_lossy(unsafe { bytes(sent.ptr, sent.len) });
    (!sent.is_empty()).then(|| sent.chars().filter(|c| !invisible(*c)).collect())
}

fn invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

#[cfg(test)]
pub(crate) mod layout {
    use super::*;

    pub(crate) fn sizes() -> Vec<(&'static str, usize)> {
        vec![
            ("GhosttyTerminalProgramStatus", std::mem::size_of::<Report>()),
            ("GhosttyTerminalSemanticPrompt", std::mem::size_of::<SemanticPrompt>()),
        ]
    }

    pub(crate) fn offsets() -> Vec<(&'static str, &'static str, usize)> {
        vec![
            ("GhosttyTerminalProgramStatus", "kind", std::mem::offset_of!(Report, kind)),
            ("GhosttyTerminalProgramStatus", "progress", std::mem::offset_of!(Report, progress)),
            ("GhosttyTerminalProgramStatus", "id", std::mem::offset_of!(Report, id)),
            ("GhosttyTerminalProgramStatus", "app", std::mem::offset_of!(Report, app)),
            ("GhosttyTerminalProgramStatus", "title", std::mem::offset_of!(Report, title)),
            ("GhosttyTerminalProgramStatus", "message", std::mem::offset_of!(Report, message)),
            ("GhosttyTerminalSemanticPrompt", "prompt_kind", std::mem::offset_of!(SemanticPrompt, prompt_kind)),
            ("GhosttyTerminalSemanticPrompt", "has_exit_code", std::mem::offset_of!(SemanticPrompt, has_exit_code)),
            ("GhosttyTerminalSemanticPrompt", "exit_code", std::mem::offset_of!(SemanticPrompt, exit_code)),
            ("GhosttyTerminalSemanticPrompt", "command", std::mem::offset_of!(SemanticPrompt, command)),
            ("GhosttyTerminalSemanticPrompt", "error", std::mem::offset_of!(SemanticPrompt, error)),
        ]
    }

    pub(crate) fn enum_values() -> Vec<(&'static str, &'static str, c_int)> {
        vec![
            ("GhosttyProgramStatusState", "IDLE", STATE_IDLE),
            ("GhosttyProgramStatusState", "WORKING", STATE_WORKING),
            ("GhosttyProgramStatusState", "DONE", STATE_DONE),
            ("GhosttyProgramStatusState", "BLOCKED", STATE_BLOCKED),
            ("GhosttyProgramStatusState", "ERROR", STATE_ERROR),
            ("GhosttyProgramStatusState", "CLEAR", STATE_CLEAR),
            ("GhosttyProgramStatusKind", "PERMISSION", KIND_PERMISSION),
            ("GhosttyProgramStatusKind", "QUESTION", KIND_QUESTION),
            ("GhosttyProgramStatusKind", "AUTH", KIND_AUTH),
            ("GhosttySemanticPromptKind", "PROMPT_START", PROMPT_START),
            ("GhosttySemanticPromptPromptKind", "PRIMARY", PROMPT_PRIMARY),
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{Clipboard, Hooks, Term};

    #[derive(Debug, PartialEq)]
    enum Heard {
        Status(ProgramStatus),
        Prompt,
        Sent(Vec<u8>),
    }

    struct Listener(Arc<Mutex<Vec<Heard>>>);

    impl Hooks for Listener {
        fn write_pty(&self, bytes: &[u8]) {
            self.0.lock().unwrap().push(Heard::Sent(bytes.to_vec()));
        }
        fn title_changed(&self, _: &str) {}
        fn pwd_changed(&self, _: &[u8]) {}
        fn bell(&self) {}
        fn notification(&self, _: &str, _: &str) {}
        fn clipboard_write(&self, _: Clipboard, _: &str) {}
        fn program_status(&self, report: ProgramStatus) {
            self.0.lock().unwrap().push(Heard::Status(report));
        }
        fn prompt_started(&self) {
            self.0.lock().unwrap().push(Heard::Prompt);
        }
    }

    fn heard(chunks: &[&[u8]]) -> Vec<Heard> {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let mut term = Term::new(80, 24, 100);
        term.set_hooks(Box::new(Listener(heard.clone())));
        for chunk in chunks {
            term.feed(chunk);
        }
        std::mem::take(&mut heard.lock().unwrap())
    }

    fn status(state: StatusState) -> ProgramStatus {
        ProgramStatus { id: None, state, kind: None, app: None, title: None, msg: None }
    }

    /// The answer goes out before the one to the DA1 behind the query: a
    /// program that gets that one first takes the protocol as unsupported.
    #[test]
    fn the_query_is_answered_before_the_da1_behind_it() {
        let heard = heard(&[b"\x1b]7501;?\x07\x1b[c"]);
        let sent: Vec<u8> = heard
            .iter()
            .flat_map(|heard| match heard {
                Heard::Sent(bytes) => bytes.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert!(sent.starts_with(b"\x1b]7501;?"), "{:?}", String::from_utf8_lossy(&sent));
        assert!(sent.windows(3).any(|w| w == b"\x1b[?"), "and the DA1 after it");
    }

    #[test]
    fn claude_codes_blocked_report_reads_whole_and_split_across_reads() {
        // "Allow Bash?" in base64, as Claude Code writes it.
        let sent = b"\x1b]7501;state=blocked:app=claude-code:kind=permission:msg=QWxsb3cgQmFzaD8=\x07";
        let expected = || {
            Heard::Status(ProgramStatus {
                kind: Some(StatusKind::Permission),
                app: Some("claude-code".into()),
                msg: Some("Allow Bash?".into()),
                ..status(StatusState::Blocked)
            })
        };
        assert_eq!(heard(&[sent]), [expected()]);
        assert_eq!(heard(&[&sent[..5], &sent[5..30], &sent[30..]]), [expected()]);
    }

    #[test]
    fn a_child_is_named_and_an_unknown_kind_is_none() {
        let heard = heard(&[b"\x1b]7501;state=blocked:id=build/test:kind=payment\x07"]);
        let expected = ProgramStatus { id: Some("build/test".into()), ..status(StatusState::Blocked) };
        assert_eq!(heard, [Heard::Status(expected)]);
    }

    #[test]
    fn invisible_formatting_is_taken_out_of_text() {
        // "a\u{202e}b"
        let heard = heard(&[b"\x1b]7501;state=done:msg=YeKArmI=\x07"]);
        assert_eq!(heard, [Heard::Status(ProgramStatus { msg: Some("ab".into()), ..status(StatusState::Done) })]);
    }

    #[test]
    fn a_report_breaking_the_rules_is_dropped() {
        // An unknown state, a control character in the message, no state.
        assert_eq!(heard(&[b"\x1b]7501;state=sleeping\x07"]), []);
        assert_eq!(heard(&[b"\x1b]7501;state=done:msg=YQdi\x07"]), []);
        assert_eq!(heard(&[b"\x1b]7501;app=x\x07"]), []);
    }

    /// A prompt of the shell is heard; the marks after it, and the prompt
    /// of a line continued, are not.
    #[test]
    fn a_prompt_is_heard_where_it_begins() {
        assert_eq!(heard(&[b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07"]), [Heard::Prompt]);
        assert_eq!(heard(&[b"\x1b]133;A;aid=1\x07"]), [Heard::Prompt]);
        assert_eq!(heard(&[b"\x1b]133;A;k=s\x07"]), []);
    }
}
