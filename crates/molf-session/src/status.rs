//! What a program says about itself through the Program Status Protocol
//! (OSC 7501), and where a shell prompt begins (OSC 133 A), read off the pty
//! before the engine sees the bytes.
//!
//! The engine does not know OSC 7501 and gives no callback for OSC 133, so
//! the stream is looked at on the way in. Only the two prefixes are kept:
//! every other OSC — titles, folders, clipboards — passes by unbuffered, and a
//! chunk with no `ESC` in it costs one scan for that byte.
//!
//! The protocol: <https://superlogical.com/rex/docs/build/program-status>
//! (revision 0.4). Claude Code reports through it once the terminal answers
//! its query; Codex reports unasked (D297).
//!
//! A program inside tmux wraps what it sends in tmux's passthrough
//! (`ESC P tmux; …`), and tmux unwraps it before it reaches us — when its
//! `allow-passthrough` lets it; without that tmux drops the OSC and there is
//! nothing here to recover. So the wrapper is never seen on this side.

use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};

/// A whole sequence longer than this is discarded (the protocol's limit).
const MAX_SEQUENCE: usize = 4096;
const MAX_KEY: usize = 16;
const MAX_APP: usize = 32;
const MAX_ID: usize = 128;
const MAX_ID_SEGMENT: usize = 32;
const MAX_ID_DEPTH: usize = 8;
const MAX_MSG_ENCODED: usize = 2732;
const MAX_MSG: usize = 2048;
const MAX_TITLE_ENCODED: usize = 256;
const MAX_TITLE: usize = 192;

/// What the answer to `OSC 7501 ; ?` is: the default states and kinds, so
/// nothing needs listing. It goes back before the engine answers the DA1
/// that follows the query, which is how a program tells "supported" from
/// "not" without waiting.
pub(crate) const QUERY_REPLY: &[u8] = b"\x1b]7501;?\x1b\\";

/// One report, checked against the protocol's limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramStatus {
    /// The record's path; `None` is the root record, the program itself.
    pub id: Option<String>,
    pub state: StatusState,
    /// What a blocked program needs: `permission`, `question`, `auth`, or a
    /// word a later revision adds.
    pub kind: Option<String>,
    pub app: Option<String>,
    pub progress: Option<u8>,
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
    Clear,
}

/// What the scanner found in a chunk, in the order it came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    Query,
    Status(ProgramStatus),
    Prompt,
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Ground,
    Escape,
    /// Inside an OSC whose prefix may still be one of ours.
    Osc,
    /// Inside an OSC that is not ours, or ours but too long: waiting for its
    /// end without keeping it.
    Skip,
    /// `ESC` inside an OSC: `\` ends it, anything else abandons it.
    OscEscape {
        skipping: bool,
    },
}

/// Carries a sequence split across reads.
#[derive(Debug, Default)]
pub(crate) struct Scanner {
    state: State,
    buf: Vec<u8>,
}

impl Scanner {
    pub(crate) fn scan(&mut self, bytes: &[u8], found: &mut Vec<Found>) {
        let mut rest = bytes;
        while !rest.is_empty() {
            if matches!(self.state, State::Ground) {
                // The hot path: plain output has no ESC to look at.
                let Some(at) = rest.iter().position(|&b| b == 0x1b) else { return };
                self.state = State::Escape;
                rest = &rest[at + 1..];
                continue;
            }
            let byte = rest[0];
            rest = &rest[1..];
            self.step(byte, found);
        }
    }

    fn step(&mut self, byte: u8, found: &mut Vec<Found>) {
        self.state = match std::mem::take(&mut self.state) {
            State::Ground => State::Ground,
            State::Escape if byte == b']' => {
                self.buf.clear();
                State::Osc
            }
            State::Escape if byte == 0x1b => State::Escape,
            State::Escape => State::Ground,
            // BEL ends any OSC; a skipped one left nothing to finish.
            State::Osc | State::Skip if byte == 0x07 => {
                self.finish(found);
                State::Ground
            }
            State::Osc => match byte {
                0x1b => State::OscEscape { skipping: false },
                // CAN and SUB abandon a sequence, as in any VT parser.
                0x18 | 0x1a => State::Ground,
                _ => {
                    self.buf.push(byte);
                    if self.buf.len() > MAX_SEQUENCE || !ours(&self.buf) {
                        self.buf.clear();
                        State::Skip
                    } else {
                        State::Osc
                    }
                }
            },
            State::Skip => match byte {
                0x1b => State::OscEscape { skipping: true },
                0x18 | 0x1a => State::Ground,
                _ => State::Skip,
            },
            State::OscEscape { skipping } => {
                if byte == b'\\' {
                    if !skipping {
                        self.finish(found);
                    }
                    State::Ground
                } else if byte == b']' {
                    // An ESC that starts the next OSC abandons this one.
                    self.buf.clear();
                    State::Osc
                } else {
                    State::Ground
                }
            }
        };
    }

    fn finish(&mut self, found: &mut Vec<Found>) {
        let body = std::mem::take(&mut self.buf);
        if let Some(rest) = body.strip_prefix(b"7501;") {
            if rest.first() == Some(&b'?') {
                found.push(Found::Query);
            } else if let Some(status) = parse(rest) {
                found.push(Found::Status(status));
            }
        } else if body == b"133;A" || body.starts_with(b"133;A;") {
            found.push(Found::Prompt);
        }
    }
}

/// Whether what has been read of an OSC can still become one we keep.
fn ours(buf: &[u8]) -> bool {
    const PREFIXES: [&[u8]; 2] = [b"7501;", b"133;A"];
    PREFIXES.iter().any(|prefix| {
        let n = buf.len().min(prefix.len());
        buf[..n] == prefix[..n]
    })
}

/// A report, or `None` when any part of it breaks the protocol: a report is
/// taken whole or not at all.
fn parse(body: &[u8]) -> Option<ProgramStatus> {
    let body = std::str::from_utf8(body).ok()?;
    let mut status = ProgramStatus {
        id: None,
        state: StatusState::Clear,
        kind: None,
        app: None,
        progress: None,
        title: None,
        msg: None,
    };
    let mut state = None;
    // `id` and `app` are names, not text: anything but a printable ASCII
    // word voids the report, as a control character in `msg` does — `app`
    // reaches every client as the agent's name. `kind` is never shown,
    // only matched: one this build does not know, however spelt, is no
    // kind (S8), and the state it came with still counts.
    let word = |value: &str| value.bytes().all(|b| b.is_ascii_graphic());
    for pair in body.split(':') {
        // A malformed pair is skipped; the rest of the report still counts.
        let Some((key, value)) = pair.split_once('=') else { continue };
        if key.len() > MAX_KEY {
            continue;
        }
        // The last of a repeated key wins, so each arm overwrites.
        match key {
            "state" => {
                state = Some(match value {
                    "idle" => StatusState::Idle,
                    "working" => StatusState::Working,
                    "done" => StatusState::Done,
                    "blocked" => StatusState::Blocked,
                    "error" => StatusState::Error,
                    "clear" => StatusState::Clear,
                    _ => return None,
                })
            }
            "id" => {
                let segments: Vec<&str> = value.split('/').collect();
                if value.len() > MAX_ID
                    || !word(value)
                    || segments.len() > MAX_ID_DEPTH
                    || segments.iter().any(|s| s.is_empty() || s.len() > MAX_ID_SEGMENT)
                {
                    return None;
                }
                status.id = Some(value.to_string());
            }
            "kind" => status.kind = (value.len() <= MAX_KEY && word(value)).then(|| value.to_string()),
            "app" => {
                if value.len() > MAX_APP || !word(value) {
                    return None;
                }
                status.app = Some(value.to_string());
            }
            "progress" => status.progress = value.parse().ok().filter(|p| *p <= 100),
            "msg" => status.msg = Some(text(value, MAX_MSG_ENCODED, MAX_MSG)?),
            "title" => status.title = Some(text(value, MAX_TITLE_ENCODED, MAX_TITLE)?),
            // Unknown keys are how the protocol grows.
            _ => {}
        }
    }
    status.state = state?;
    Some(status)
}

/// A base64 field, decoded. Text with a control character in it voids the
/// report; invisible formatting is dropped, so a message cannot reorder what
/// a person reads around it.
fn text(encoded: &str, max_encoded: usize, max: usize) -> Option<String> {
    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    if encoded.len() > max_encoded {
        return None;
    }
    let decoded = LENIENT.decode(encoded).ok()?;
    if decoded.len() > max {
        return None;
    }
    let text = String::from_utf8(decoded).ok()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    Some(text.chars().filter(|c| !invisible(*c)).collect())
}

fn invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_all(chunks: &[&[u8]]) -> Vec<Found> {
        let mut scanner = Scanner::default();
        let mut found = Vec::new();
        for chunk in chunks {
            scanner.scan(chunk, &mut found);
        }
        found
    }

    fn status(state: StatusState) -> ProgramStatus {
        ProgramStatus { id: None, state, kind: None, app: None, progress: None, title: None, msg: None }
    }

    #[test]
    fn a_query_is_found_with_either_terminator() {
        assert_eq!(scan_all(&[b"\x1b]7501;?\x07"]), vec![Found::Query]);
        assert_eq!(scan_all(&[b"\x1b]7501;?\x1b\\\x1b[c"]), vec![Found::Query]);
    }

    #[test]
    fn claude_codes_blocked_report_reads_whole() {
        // "Allow Bash?" in base64, as Claude Code writes it.
        let found = scan_all(&[b"\x1b]7501;state=blocked:app=claude-code:kind=permission:msg=QWxsb3cgQmFzaD8=\x07"]);
        let expected = ProgramStatus {
            kind: Some("permission".into()),
            app: Some("claude-code".into()),
            msg: Some("Allow Bash?".into()),
            ..status(StatusState::Blocked)
        };
        assert_eq!(found, vec![Found::Status(expected)]);
    }

    #[test]
    fn a_sequence_split_across_reads_is_put_back_together() {
        let found = scan_all(&[b"out\x1b]75", b"01;state=wor", b"king:app=codex\x1b", b"\\more"]);
        let expected = ProgramStatus { app: Some("codex".into()), ..status(StatusState::Working) };
        assert_eq!(found, vec![Found::Status(expected)]);
    }

    #[test]
    fn a_prompt_mark_is_found_and_other_osc_pass_by() {
        let found =
            scan_all(&[b"\x1b]0;title\x07\x1b]133;A\x07\x1b]133;B\x07\x1b]7;file:///x\x1b\\\x1b]133;A;aid=1\x07"]);
        assert_eq!(found, vec![Found::Prompt, Found::Prompt]);
    }

    #[test]
    fn a_report_breaking_the_rules_is_dropped_whole() {
        // An unknown state, a control character in the message, an id too deep.
        let control = b"\x1b]7501;state=done:msg=YQdi\x07"; // "a\x07b"
        let deep = b"\x1b]7501;state=done:id=a/b/c/d/e/f/g/h/i\x07";
        assert!(scan_all(&[b"\x1b]7501;state=sleeping\x07", control, deep]).is_empty());
        // A name with a line break in it.
        let app = "\x1b]7501;state=done:app=co\ndex\x07";
        assert!(scan_all(&[app.as_bytes()]).is_empty());
        // No state at all.
        assert!(scan_all(&[b"\x1b]7501;app=x\x07"]).is_empty());
    }

    /// S8: a kind this build cannot read — too long, a bidi mark in it — is
    /// no kind; the agent still waits.
    #[test]
    fn an_unreadable_kind_is_none_and_the_state_counts() {
        let long = b"\x1b]7501;state=blocked:kind=permission_request_v2\x07";
        let bidi = "\x1b]7501;state=blocked:kind=perm\u{202e}ission\x07";
        let found = scan_all(&[long, bidi.as_bytes()]);
        assert_eq!(found, vec![Found::Status(status(StatusState::Blocked)); 2]);
    }

    #[test]
    fn malformed_pairs_and_unknown_keys_are_skipped_and_the_last_value_wins() {
        let found = scan_all(&[b"\x1b]7501;junk:state=idle:colour=red:state=done:progress=101\x07"]);
        assert_eq!(found, vec![Found::Status(status(StatusState::Done))]);
    }

    #[test]
    fn invisible_formatting_is_taken_out_of_text() {
        // "a\u{202e}b"
        let found = scan_all(&[b"\x1b]7501;state=done:msg=YeKArmI=\x07"]);
        assert_eq!(found, vec![Found::Status(ProgramStatus { msg: Some("ab".into()), ..status(StatusState::Done) })]);
    }

    #[test]
    fn an_overlong_sequence_is_dropped_and_scanning_goes_on() {
        let mut long = b"\x1b]7501;state=done:msg=".to_vec();
        long.extend(std::iter::repeat_n(b'A', MAX_SEQUENCE));
        long.extend(b"\x07\x1b]133;A\x07");
        assert_eq!(scan_all(&[&long]), vec![Found::Prompt]);
    }

    #[test]
    fn an_abandoned_sequence_does_not_swallow_the_next() {
        assert_eq!(scan_all(&[b"\x1b]7501;state=do\x18\x1b]7501;?\x07"]), vec![Found::Query]);
        assert_eq!(scan_all(&[b"\x1b]7501;state=do\x1b]7501;?\x07"]), vec![Found::Query]);
    }
}
