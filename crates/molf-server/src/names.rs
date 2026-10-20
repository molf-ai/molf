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

/// What Claude Code shows before the conversation has a name.
const CLAUDE_PLACEHOLDER: &str = "Claude Code";

/// The conversation's name in a title the reporting program set, as written
/// — uncleaned. `None` for a program whose title is not a name: Codex's
/// default title is a spinner and the folder, with no conversation name in
/// it (research/codex-terminal-title).
pub fn agent_title<'a>(app: &str, title: &'a str) -> Option<&'a str> {
    match app {
        // With the protocol Claude Code drops the status glyph it otherwise
        // leads its title with (D297), so the title is the name as it is.
        "claude-code" => {
            let name = title.trim();
            (!name.is_empty() && name != CLAUDE_PLACEHOLDER).then_some(name)
        }
        _ => None,
    }
}

/// How much of a program's notification is kept: a title is a line, a body
/// a few; the note on a desktop shows less still.
const NOTICE_TITLE_CHARS: usize = 128;
const NOTICE_BODY_CHARS: usize = 1024;

/// A program's notification, cleaned like a name — invisible and control
/// characters out, whitespace folded — and cut to size; `None` when nothing
/// readable is left.
pub fn notice(title: &str, body: &str) -> Option<molf_proto::ProgramNotice> {
    let clean = |text: &str, max: usize| {
        let folded = text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty());
        let line: String =
            folded.map(|w| w.chars().filter(|c| !is_invisible(*c)).collect::<String>()).collect::<Vec<_>>().join(" ");
        if line.chars().count() > max {
            let mut cut: String = line.chars().take(max).collect();
            cut.push('…');
            cut
        } else {
            line
        }
    };
    let (title, body) = (clean(title, NOTICE_TITLE_CHARS), clean(body, NOTICE_BODY_CHARS));
    // OSC 777 with a title and no body: the title is what there is to say.
    match (title.is_empty(), body.is_empty()) {
        (true, true) => None,
        (false, true) => Some(molf_proto::ProgramNotice { title: String::new(), body: title }),
        _ => Some(molf_proto::ProgramNotice { title, body }),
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
    fn a_notice_is_cleaned_and_a_title_alone_becomes_the_body() {
        let notice = notice("", "Build\n\tdone\u{202e} ok").unwrap();
        assert_eq!((notice.title.as_str(), notice.body.as_str()), ("", "Build done ok"));
        let titled = notice_of("Tests", "");
        assert_eq!((titled.title.as_str(), titled.body.as_str()), ("", "Tests"));
        assert!(super::notice(" ", "\u{200b}").is_none());
        let long = super::notice("", &"word ".repeat(400)).unwrap();
        assert!(long.body.ends_with('…') && long.body.chars().count() == NOTICE_BODY_CHARS + 1);
    }

    fn notice_of(title: &str, body: &str) -> molf_proto::ProgramNotice {
        super::notice(title, body).unwrap()
    }

    #[test]
    fn claude_codes_title_names_unless_it_is_the_placeholder() {
        assert_eq!(agent_title("claude-code", "Shim loop fix"), Some("Shim loop fix"));
        assert_eq!(agent_title("claude-code", " Claude Code "), None);
        assert_eq!(agent_title("codex", "⠋ molf"), None);
    }
}
