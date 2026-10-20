//! The two account-local startup consents verified against Claude Code
//! 2.1.305 (D453). No choices are inferred from an arbitrary Yes or Enter.

use molf_session::Session;
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub const CONTINUATION: &str = "Continue where you left off.";
pub const RESTART_CONTINUATION: &str = "Continue where you left off — the session was restarted mid-turn.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    Trust,
    Bypass,
}

impl Consent {
    pub fn index(self) -> usize {
        match self {
            Self::Trust => 0,
            Self::Bypass => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dialog {
    pub consent: Consent,
    pub selected: bool,
    pub direction: &'static str,
}

pub fn screen(session: &Session) -> String {
    let bar = session.scrollbar();
    let size = session.size();
    let Some(last) = bar.total.checked_sub(1) else { return String::new() };
    session.read_text((bar.total.saturating_sub(u64::from(size.rows)), 0), (last, size.cols - 1)).unwrap_or_default()
}

pub fn dialog(text: &str, cwd: &Path, bypass: bool) -> Option<Dialog> {
    let lines: Vec<_> = text.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
    let footer = *lines.last()?;
    if footer != "Enter to confirm · Esc to cancel" {
        return None;
    }
    let (consent, yes, no) = if lines.contains(&"Accessing workspace:")
        && lines.contains(&cwd.to_str()?)
        && text.contains("Quick safety check: Is this a project you created or one you trust?")
    {
        (Consent::Trust, "Yes, I trust this folder", "No, exit")
    } else if bypass && lines.contains(&"WARNING: Claude Code running in Bypass Permissions mode") {
        (Consent::Bypass, "Yes, I accept", "No, exit")
    } else {
        return None;
    };
    // Exact option rows and the footer at the bottom exclude quoted text
    // elsewhere in a resumed conversation and partial repaints.
    let options = lines.get(lines.len().checked_sub(3)?..lines.len() - 1)?;
    let label = |line: &str| line.strip_prefix('❯').unwrap_or(line).trim().to_owned();
    let accept = options.iter().position(|line| label(line) == yes)?;
    let reject = options.iter().position(|line| label(line) == no)?;
    let focus = options.iter().position(|line| line.starts_with('❯'))?;
    if accept == reject || options.iter().filter(|line| line.starts_with('❯')).count() != 1 {
        return None;
    }
    Some(Dialog { consent, selected: focus == accept, direction: if accept > focus { "down" } else { "up" } })
}

/// SessionStart alone is too early: only the empty input between the two
/// rules, with the cursor inside it, is a place to paste a continuation.
pub fn prompt(session: &Session) -> bool {
    let Some((at, before)) = session.text_before_cursor() else { return false };
    if before.trim() != "❯" || at.row == 0 {
        return false;
    }
    let rule = |row| {
        session.read_text((row, 0), (row, session.size().cols - 1)).is_some_and(|text| {
            let text = text.trim();
            text.chars().count() >= 8 && text.chars().all(|c| c == '─')
        })
    };
    rule(at.row - 1) && rule(at.row + 1)
}

/// Read only the last 64 KiB once, after stopping the old process. The
/// final main-conversation record wins; an old limit is not a new request.
pub fn interrupted(path: &Path) -> bool {
    let read = || -> Option<bool> {
        if !path.metadata().ok()?.is_file() {
            return None;
        }
        let mut file = std::fs::File::open(path).ok()?;
        let start = file.metadata().ok()?.len().saturating_sub(64 * 1024);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut bytes = Vec::new();
        file.take(64 * 1024).read_to_end(&mut bytes).ok()?;
        let bytes = if start > 0 { &bytes[bytes.iter().position(|b| *b == b'\n')? + 1..] } else { &bytes };
        for line in bytes.split(|b| *b == b'\n').rev() {
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else { continue };
            if value["isSidechain"] == true || !matches!(value["type"].as_str(), Some("assistant" | "user")) {
                continue;
            }
            return Some(
                (value["isApiErrorMessage"] == true && value["error"] == "rate_limit")
                    || value["isAbortedMidStream"] == true
                    || value["message"]["content"].as_array().is_some_and(|blocks| {
                        blocks.iter().any(|b| {
                            b["type"] == "text"
                                && matches!(
                                    b["text"].as_str(),
                                    Some(
                                        "[Request interrupted by user]" | "[Request interrupted by user for tool use]"
                                    )
                                )
                        })
                    }),
            );
        }
        None
    };
    read().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRUST: &str = "Accessing workspace:\n/work\nQuick safety check: Is this a project you created or one you trust?\n❯ No, exit\n  Yes, I trust this folder\nEnter to confirm · Esc to cancel";
    const BYPASS: &str = "WARNING: Claude Code running in Bypass Permissions mode\n❯ No, exit\n  Yes, I accept\nEnter to confirm · Esc to cancel";

    #[test]
    fn consents_require_the_whole_dialog_and_the_original_mode_and_folder() {
        assert_eq!(dialog(TRUST, Path::new("/work"), false).unwrap().direction, "down");
        assert!(dialog(TRUST, Path::new("/elsewhere"), true).is_none());
        assert!(dialog(BYPASS, Path::new("/work"), false).is_none());
        assert_eq!(dialog(BYPASS, Path::new("/work"), true).unwrap().consent, Consent::Bypass);
        assert!(dialog(&format!("{TRUST}\n❯ user input"), Path::new("/work"), true).is_none());
        assert!(
            dialog("Switch model?\n❯ Yes, switch\nEnter to confirm · Esc to cancel", Path::new("/work"), true)
                .is_none()
        );
    }

    /// Captured from the real 2.1.305 CLI in the disposable secondary
    /// config. Replaying ANSI through our engine checks cursor positioning,
    /// whitespace and selection rows as well as the literal labels.
    #[cfg(unix)]
    #[test]
    fn real_startup_frames_are_recognized_after_terminal_rendering() {
        use std::{
            sync::Arc,
            time::{Duration, Instant},
        };
        let frames: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/claude-startup-2.1.305.json")).unwrap();
        for (name, consent) in [("trust", Some(Consent::Trust)), ("bypass", Some(Consent::Bypass)), ("prompt", None)] {
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), frames[name].as_str().unwrap()).unwrap();
            let mut launch = molf_session::Launch::shell(std::env::temp_dir());
            launch.program = "/bin/sh".into();
            launch.args = vec![
                "-c".into(),
                "stty raw -echo; cat \"$1\"; sleep 30".into(),
                "replay".into(),
                file.path().display().to_string(),
            ];
            launch.cols = 110;
            launch.rows = 35;
            let session = Session::spawn(molf_session::PtyId(1), launch, Arc::new(|_, _| {})).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let recognized = loop {
                let found = match consent {
                    Some(expected) => dialog(&screen(&session), Path::new("/tmp/flof-d453-fixture0/project"), true)
                        .is_some_and(|d| d.consent == expected && !d.selected && d.direction == "down"),
                    None => prompt(&session),
                };
                if found || Instant::now() >= deadline {
                    break found;
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            let shown = screen(&session);
            session.kill();
            assert!(recognized, "{name}: {shown:?}");
        }
    }

    #[test]
    fn only_a_final_interrupted_or_limit_record_needs_continuation() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let limit = r#"{"type":"assistant","isApiErrorMessage":true,"error":"rate_limit"}"#;
        for last in [
            limit,
            r#"{"type":"assistant","isAbortedMidStream":true}"#,
            r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        ] {
            std::fs::write(file.path(), format!("{last}\n{{\"type\":\"progress\"}}\n")).unwrap();
            assert!(interrupted(file.path()));
        }
        for last in [
            r#"{"type":"assistant","message":{"content":"Done"}}"#,
            r#"{"type":"user","message":{"content":"rate_limit"}}"#,
        ] {
            std::fs::write(file.path(), format!("{limit}\n{last}\n")).unwrap();
            assert!(!interrupted(file.path()));
        }
    }
}
