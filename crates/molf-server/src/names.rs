//! A session's name, and where it comes from.
//!
//! The ladder is `user > agent > default` (D21, D106): a name the person
//! typed is never overwritten; an agent names a session that has no better
//! name by the name it gave the conversation, as often as that changes; the
//! folder is what is left. The terminal's live title is deliberately not on
//! the ladder — it changes twice per shell command, which is exactly the
//! flicker the list must not show.
//!
//! A title is a model's output and untrusted: newlines, control characters,
//! bidi marks, the status glyphs some agents put in front of their titles.
//! Everything that is not a word is dropped before the text is cut to size.

/// A character ceiling for a name, since a model's title can be long.
const NAME_CHARS: usize = 48;

/// The glyphs Claude Code leads its title with while it does not report
/// through OSC 7501; with the protocol it drops them (D297).
const CLAUDE_GLYPHS: [char; 3] = ['✳', '◐', '◑'];

/// What Claude Code shows before the conversation has a name.
const CLAUDE_PLACEHOLDER: &str = "Claude Code";

/// The conversation's name in a title the reporting program set, as written
/// — uncleaned. `None` for a program whose title is not a name: Codex's
/// default title is a spinner and the folder, with no conversation name in
/// it (research/codex-terminal-title).
pub fn agent_title<'a>(app: &str, title: &'a str) -> Option<&'a str> {
    match app {
        "claude-code" => {
            let name = title.strip_prefix(CLAUDE_GLYPHS).map(str::trim_start).unwrap_or(title).trim();
            (!name.is_empty() && name != CLAUDE_PLACEHOLDER).then_some(name)
        }
        _ => None,
    }
}

/// A name from the agent's own name for the conversation, or `None` when
/// nothing readable is left — the caller keeps the name it has rather than
/// blanking it.
pub fn from_title(title: &str) -> Option<String> {
    let mut words = title.split(|c: char| c.is_whitespace() || c.is_control()).filter_map(clean_word);
    let mut name = words.next()?;
    for word in words {
        if name.chars().count() + 1 + word.chars().count() > NAME_CHARS {
            break;
        }
        name.push(' ');
        name.push_str(&word);
    }
    if name.chars().count() > NAME_CHARS {
        name = name.chars().take(NAME_CHARS).collect();
        name.push('…');
    }
    Some(name)
}

/// A word with its decoration stripped: invisible characters gone, leading
/// glyphs that are not letters, digits or opening punctuation gone. An empty
/// result is not a word.
fn clean_word(raw: &str) -> Option<String> {
    let visible: String = raw.chars().filter(|c| !is_invisible(*c)).collect();
    let word = visible.trim_start_matches(|c: char| !(c.is_alphanumeric() || is_opening(c)));
    (!word.is_empty()).then(|| word.to_string())
}

fn is_opening(c: char) -> bool {
    matches!(c, '"' | '\'' | '(' | '[' | '{' | '«' | '“' | '‘' | '`' | '$' | '@' | '#' | '/' | '~' | '.')
}

/// Zero-width and bidi characters: they render as nothing or as a phantom
/// margin, and `trim` does not know them because they are not whitespace.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
    ) || c.is_control()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_keeps_all_its_words_that_fit() {
        assert_eq!(
            from_title("Работа с molf через собственный демон и трей").as_deref(),
            Some("Работа с molf через собственный демон и трей")
        );
        assert_eq!(from_title("✳ Fix\nthe\u{200B} build").as_deref(), Some("Fix the build"));
        assert_eq!(from_title("  "), None);
        assert_eq!(from_title("→ → →"), None);
    }

    #[test]
    fn a_long_title_is_cut_to_size() {
        let long = from_title("supercalifragilisticexpialidocious_identifier_that_goes_on another word").unwrap();
        assert!(long.chars().count() <= NAME_CHARS + 1, "{long}");
        assert!(long.ends_with('…'), "{long}");
    }

    #[test]
    fn a_word_keeps_its_opening_punctuation() {
        assert_eq!(from_title("\"quoted\" start").as_deref(), Some("\"quoted\" start"));
        assert_eq!(from_title("./scripts/run.sh fails").as_deref(), Some("./scripts/run.sh fails"));
    }

    #[test]
    fn claude_codes_title_names_with_or_without_its_glyph() {
        assert_eq!(agent_title("claude-code", "Shim loop fix"), Some("Shim loop fix"));
        assert_eq!(agent_title("claude-code", "◐ Shim loop fix"), Some("Shim loop fix"));
        assert_eq!(agent_title("claude-code", "✳ Claude Code"), None);
        assert_eq!(agent_title("claude-code", "Claude Code"), None);
        assert_eq!(agent_title("codex", "⠋ molf"), None);
    }
}
