//! What is wrong with a configuration file, as data (C3).
//!
//! A problem is a file, a place and a kind with the facts in it. The sentence
//! is the interface's: one whole catalogue message per kind, the facts in its
//! slots (L5). Nothing here is English meant for a person — the only text a
//! kind carries is a `detail` from somebody else's parser or from the system,
//! shown verbatim because there is nothing to translate it from.
//!
//! One type for `settings.json`, `daemon.json` and `keymap.json`: the window
//! lists the problems of all its files together, and a type per file would
//! only be glued back into one at the point of display.

/// Something in a configuration file that could not be applied, or should not
/// have been written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// `settings.json`, `keymap.json`, `default-linux.json`, …
    pub file: &'static str,
    /// Where in the file; `None` for a problem about the file as a whole.
    pub place: Option<Place>,
    pub kind: ProblemKind,
}

/// For the log; a person reads the catalogue's sentence instead.
impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.place {
            Some(Place { line, column }) => write!(f, "{}:{line}:{column}: {:?}", self.file, self.kind),
            None => write!(f, "{}: {:?}", self.file, self.kind),
        }
    }
}

/// 1-based, columns counted in characters — what an editor shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub line: u32,
    pub column: u32,
}

impl Place {
    /// The place of a byte offset into `text`.
    pub fn at(text: &str, offset: usize) -> Place {
        let before = &text[..offset.min(text.len())];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(1, |last| last.chars().count() + 1);
        Place { line: line as u32, column: column as u32 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProblemKind {
    // --- any file ---------------------------------------------------------
    /// The file exists and could not be read. The last valid configuration
    /// stays.
    Read {
        detail: String,
    },
    /// The text is not JSONC. The whole file is not applied; the last valid
    /// configuration stays.
    Syntax {
        detail: String,
    },
    /// The text parses, but its root is not an object.
    NotAnObject,

    // --- settings.json, daemon.json --------------------------------------
    /// A key inside a known section that nothing reads. Kept in the file,
    /// applied to nothing.
    UnknownKey {
        key: String,
        near: Option<String>,
    },
    /// A section of an earlier molf, now under another name (D209): said,
    /// with the new name, and applied to nothing until it is renamed.
    Renamed {
        key: String,
        now: String,
    },
    /// A value of the wrong type or out of range. The key keeps its last
    /// valid value.
    BadValue {
        key: String,
        detail: String,
    },
    /// The file could not be applied key by key, and the built-in defaults
    /// are in use. Cannot happen while the defaults fit the type.
    Unrepairable,

    // --- keymap.json ------------------------------------------------------
    /// A top-level field other than `$schema` and `bindings`.
    UnknownKeymapField {
        field: String,
    },
    /// `bindings` at the top is not an array of sections.
    SectionsNotAnArray,
    SectionNotAnObject,
    /// A field of a section other than `context` and `bindings`.
    UnknownSectionField {
        field: String,
    },
    ContextNotAString,
    /// `bindings` of a section is not an object of keys.
    RowsNotAnObject,
    /// A row's value is not a name, `[name, argument]` or `null`.
    BadBinding,
    /// The context cannot be read; the whole section is dropped.
    BadContext {
        error: ContextError,
    },
    /// Almost a context of ours: most likely a typo.
    UnknownContext {
        name: String,
        near: String,
    },
    UnknownCommand {
        name: String,
        near: Option<String>,
    },
    BadArgument {
        command: String,
        error: ArgumentError,
    },
    BadKeystroke {
        written: String,
        error: KeystrokeError,
    },
    /// One key twice in one context of one file (K13). The later row wins.
    BoundTwice {
        keystrokes: String,
        winner: String,
        loser: String,
    },
    /// GPUI refused a binding this crate accepted. `detail` is GPUI's.
    Refused {
        detail: String,
    },
}

impl ProblemKind {
    /// Whether the file is not applied as a whole, or what should be kept
    /// may be lost — D157's error — rather than one entry passed over while
    /// the rest works. Decided here, where the kinds are made, so that the
    /// window for its own files and the daemon for `daemon.json` colour them
    /// alike (D330).
    pub fn stops_the_file(&self) -> bool {
        matches!(
            self,
            ProblemKind::Read { .. }
                | ProblemKind::Syntax { .. }
                | ProblemKind::NotAnObject
                | ProblemKind::Unrepairable
        )
    }
}

/// Why a context predicate cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextError {
    Unexpected {
        character: char,
    },
    /// The text ends where a name was expected.
    Truncated,
    /// A `(` is never closed.
    Unclosed,
}

/// Why a keystroke is not one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeystrokeError {
    /// Nothing but whitespace.
    Empty,
    NotAModifier {
        modifier: String,
    },
    /// Modifiers and no key after them.
    NoKey,
    NotAKey {
        key: String,
    },
}

/// Why the arguments written for a command do not fit it. `field` is `None`
/// when the command takes one bare value rather than named fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgumentError {
    /// The command takes no argument.
    Unexpected,
    /// `example` is a whole binding value that would fit, as JSON.
    Missing {
        example: String,
    },
    /// The argument is a set of named fields; `example` shows them, as JSON.
    NotAnObject {
        example: String,
    },
    MissingField {
        field: String,
    },
    UnknownField {
        field: String,
    },
    NotANumber {
        field: Option<String>,
    },
    NotAString {
        field: Option<String>,
    },
    /// `choices` lists the allowed values as JSON strings.
    NotAChoice {
        field: Option<String>,
        choices: String,
    },
}

/// A name close enough to one of `candidates` to be a typo of it: a
/// transposition, a dropped or a doubled letter, a wrong case. The allowance
/// grows with the length, so a wrong namespace in `workspace::SplitRigth` is
/// still caught; very short candidates are left out, because everything is
/// two edits away from them.
pub fn nearest<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let folded = name.to_lowercase();
    candidates
        .into_iter()
        .filter(|candidate| *candidate != name && candidate.len() > 3)
        .map(|candidate| {
            let distance = strsim::damerau_levenshtein(&folded, &candidate.to_lowercase());
            (distance, candidate)
        })
        .filter(|(distance, candidate)| *distance <= (candidate.len() / 4).max(2))
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_what_an_editor_shows() {
        let text = "{\n  \"ä\": 1\n}";
        assert_eq!(Place::at(text, 0), Place { line: 1, column: 1 });
        let offset = text.find('1').unwrap();
        assert_eq!(Place::at(text, offset), Place { line: 2, column: 8 });
    }

    #[test]
    fn typos_are_near_and_strangers_are_not() {
        let keys = ["font_size", "font_family", "cursor"];
        assert_eq!(nearest("font_sise", keys), Some("font_size"));
        assert_eq!(nearest("Font_Size", keys), Some("font_size"));
        assert_eq!(nearest("font_size", keys), None, "an exact name is no typo");
        assert_eq!(nearest("anything", keys), None);
        assert_eq!(
            nearest("workspace::SplitRigth", ["workspace::SplitRight", "workspace::SplitDown"]),
            Some("workspace::SplitRight")
        );
        assert_eq!(nearest("os", ["Terminal", "SessionList"]), None);
    }
}
