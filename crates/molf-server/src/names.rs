//! A session's name, and where it comes from.
//!
//! The ladder is `user > agent > default` (D21, D106): a name the person
//! typed is never overwritten; an agent run names a session that has no
//! better name — by its first prompt at once, then by the name the agent gave
//! the conversation, as often as that changes; the folder is what is left. The terminal's live title is deliberately not on the ladder — it
//! changes twice per shell command, which is exactly the flicker the list
//! must not show.
//!
//! Prompt text is untrusted: it arrives from the agent's hook payload with
//! whatever the person pasted (and a title is a model's output, no better) — newlines, control characters, bidi marks,
//! the status glyphs some agents put in front of their titles. Everything
//! that is not a word is dropped before the text is cut to size.

/// How many words of a prompt make a name. Enough to tell two tasks apart,
/// few enough that a column of them still scans.
const PROMPT_WORDS: usize = 6;

/// A character ceiling for a name, since six identifiers can be long.
const NAME_CHARS: usize = 48;

/// A name from the first words of a prompt, or `None` when nothing readable
/// is left — the caller keeps the name it has rather than blanking it.
pub fn from_prompt(prompt: &str) -> Option<String> {
    shorten(prompt, PROMPT_WORDS)
}

/// A name from the agent's own name for the conversation. It is already a
/// name, so no word is dropped for being late — only for not fitting.
pub fn from_title(title: &str) -> Option<String> {
    shorten(title, usize::MAX)
}

fn shorten(text: &str, max_words: usize) -> Option<String> {
    let mut words = text.split(|c: char| c.is_whitespace() || c.is_control()).filter_map(clean_word);
    let mut name = words.next()?;
    for word in words.take(max_words - 1) {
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
    fn the_first_words_of_a_prompt_become_the_name() {
        assert_eq!(
            from_prompt("fix the flaky worktree test in session.rs please").as_deref(),
            Some("fix the flaky worktree test in")
        );
        assert_eq!(from_prompt("  hello  ").as_deref(), Some("hello"));
    }

    #[test]
    fn decoration_and_invisible_characters_are_dropped() {
        assert_eq!(from_prompt("● Project overview").as_deref(), Some("Project overview"));
        assert_eq!(from_prompt("\u{200B}\u{FEFF}✓ done\n").as_deref(), Some("done"));
        assert_eq!(from_prompt("→ → →"), None);
        assert_eq!(from_prompt(""), None);
    }

    #[test]
    fn pasted_prompts_are_folded_and_cut_to_size() {
        let name = from_prompt("first line\nsecond line\n\nthird").unwrap();
        assert_eq!(name, "first line second line third");
        let long = from_prompt("supercalifragilisticexpialidocious_identifier_that_goes_on another word").unwrap();
        assert!(long.chars().count() <= NAME_CHARS + 1, "{long}");
        assert!(long.ends_with('…'), "{long}");
        let six = from_prompt("one two three four five six seven eight").unwrap();
        assert_eq!(six, "one two three four five six");
    }

    #[test]
    fn a_title_keeps_all_its_words_that_fit() {
        assert_eq!(
            from_title("Работа с molf через собственный демон и трей").as_deref(),
            Some("Работа с molf через собственный демон и трей")
        );
        assert_eq!(from_title("✳ Fix\nthe\u{200B} build").as_deref(), Some("Fix the build"));
        assert_eq!(from_title("  "), None);
    }

    #[test]
    fn a_word_keeps_its_opening_punctuation() {
        assert_eq!(from_prompt("\"quoted\" start").as_deref(), Some("\"quoted\" start"));
        assert_eq!(from_prompt("./scripts/run.sh fails").as_deref(), Some("./scripts/run.sh fails"));
    }
}
