//! Reading the three layers into bindings — and saying precisely what is wrong
//! with the parts that could not be read (K1, K2, K4, K13).
//!
//! Two properties are worth more than the code that buys them:
//!
//!   * **a broken row never breaks the file.** Everything that parses is
//!     bound; everything that does not becomes a problem with a place. A
//!     keymap is the file a person edits while the application is running,
//!     and "your file is invalid, no shortcuts for you" is the worst possible
//!     answer to a typo;
//!   * **a problem knows where it is.** Zed gave up line and column here on
//!     purpose (`crates/settings/src/keymap_file.rs:94`), because serde loses
//!     them. Reading the file as a syntax tree keeps them for free.
//!
//! Nothing here touches GPUI. Which binding wins where is GPUI's to decide
//! when a key is pressed; the loader only reports what no layer order can
//! make right — one key twice in one context of one file.

use jsonc_parser::{
    ParseOptions,
    ast::{ObjectProp, Value as Ast},
    common::Range,
};
use molf_platform::Platform;
use molf_settings::problem::{Place, Problem, ProblemKind, nearest};
use serde_json::Value;

use crate::{context, keystroke, registry};

const DEFAULT_KEYMAP: &str = include_str!("../keymaps/default.json");
const DEFAULT_KEYMAP_LINUX: &str = include_str!("../keymaps/default-linux.json");
const DEFAULT_KEYMAP_MACOS: &str = include_str!("../keymaps/default-macos.json");
const DEFAULT_KEYMAP_WINDOWS: &str = include_str!("../keymaps/default-windows.json");

/// The name of the person's file, as problems call it.
pub const USER_FILE: &str = "keymap.json";

/// Which layer a binding came from (K2). Later is stronger, and the order is
/// the whole priority rule — the same choice VSCode and Zed make. No weights,
/// no numbers in the file, nothing to reason about beyond "mine wins".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// `default.json`: the same everywhere.
    Default,
    /// `default-linux.json`, `default-macos.json` or `default-windows.json`. A layer rather than a
    /// condition inside one file, because platforms rarely differ by a
    /// modifier alone: macOS expects `cmd-d` to split because iTerm2 taught
    /// that, Linux expects `ctrl-shift` from GNOME Terminal.
    Platform,
    /// The person's `keymap.json`. Nothing outranks it.
    User,
}

impl Source {
    /// Position in the order of application; higher is stronger.
    pub(crate) fn rank(self) -> u32 {
        match self {
            Source::Default => 0,
            Source::Platform => 1,
            Source::User => 2,
        }
    }

    /// The file this layer is read from, as a problem names it.
    pub fn file(self, platform: Platform) -> &'static str {
        match (self, platform) {
            (Source::Default, _) => "default.json",
            (Source::Platform, Platform::Linux) => "default-linux.json",
            (Source::Platform, Platform::MacOs) => "default-macos.json",
            (Source::Platform, Platform::Windows) => "default-windows.json",
            (Source::User, _) => USER_FILE,
        }
    }

    fn text(self, platform: Platform) -> &'static str {
        match (self, platform) {
            (Source::Default, _) => DEFAULT_KEYMAP,
            (Source::Platform, Platform::Linux) => DEFAULT_KEYMAP_LINUX,
            (Source::Platform, Platform::MacOs) => DEFAULT_KEYMAP_MACOS,
            (Source::Platform, Platform::Windows) => DEFAULT_KEYMAP_WINDOWS,
            (Source::User, _) => unreachable!("the person's file is not embedded"),
        }
    }
}

/// One row of a keymap file.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    /// Canonical spelling (`keystroke::canonical`): what is compared.
    pub keystrokes: String,
    /// As written in the file; what GPUI is given, so its own reading of
    /// `secondary` applies.
    pub written: String,
    /// `None` is `null`: the key is taken away from everything weaker.
    pub command: Option<String>,
    pub args: Option<Value>,
    /// As written. `None` applies everywhere.
    pub context: Option<String>,
    pub source: Source,
    pub place: Place,
}

/// All three layers, read.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    /// The platform the shipped layer was chosen for.
    pub platform: Platform,
    /// In the order of application: weakest layer first, file order within.
    pub bindings: Vec<Binding>,
    pub problems: Vec<Problem>,
}

/// Read the shipped layers for `platform` and the person's file over them.
///
/// `user` is the text of `keymap.json`, or `None` if there is no file. This is
/// all a live reload is (K3): the layers are re-read from scratch, which
/// costs well under a millisecond, and the result replaces the old one.
pub fn load(platform: Platform, user: Option<&str>) -> Loaded {
    let mut loaded = Loaded { platform, bindings: Vec::new(), problems: Vec::new() };
    for source in [Source::Default, Source::Platform] {
        read_file(source.text(platform), source, &mut loaded);
    }
    if let Some(user) = user {
        read_file(user, Source::User, &mut loaded);
    }
    bound_twice(&mut loaded);
    loaded
}

impl Loaded {
    /// A problem that makes the person's file unusable as a whole, rather
    /// than a row of it. While there is one, the last text that had none
    /// stays bound (S7).
    pub(crate) fn unreadable(&self) -> Option<&Problem> {
        self.problems.iter().find(|problem| {
            problem.file == USER_FILE && matches!(problem.kind, ProblemKind::Syntax { .. } | ProblemKind::NotAnObject)
        })
    }
}

fn read_file(text: &str, source: Source, loaded: &mut Loaded) {
    let mut reader = Reader { text, file: source.file(loaded.platform), source, loaded };

    let root = match jsonc_parser::parse_to_ast(text, &Default::default(), &ParseOptions::default()) {
        Ok(parsed) => parsed.value,
        Err(error) => {
            reader.loaded.problems.push(Problem {
                file: reader.file,
                place: Some(Place { line: error.line_display() as u32, column: error.column_display() as u32 }),
                kind: ProblemKind::Syntax { detail: error.kind().to_string() },
            });
            return;
        }
    };

    let sections = match root {
        // An empty file is an empty layer: what `touch keymap.json` gives.
        None => return,
        Some(Ast::Object(object)) => {
            let mut sections = None;
            for property in object.properties {
                match (property.name.as_str(), property.value) {
                    ("$schema", _) => {}
                    ("bindings", Ast::Array(array)) => sections = Some(array),
                    ("bindings", other) => reader.problem(range_of(&other), ProblemKind::SectionsNotAnArray),
                    (unknown, _) => {
                        reader.problem(property.range, ProblemKind::UnknownKeymapField { field: unknown.to_string() })
                    }
                }
            }
            match sections {
                Some(sections) => sections,
                None => return,
            }
        }
        // The research spike's format was a root array. It was never
        // released, so there is nothing to migrate — only the problem that
        // says the root is an object now.
        Some(other) => {
            reader.problem(range_of(&other), ProblemKind::NotAnObject);
            return;
        }
    };

    for section in sections.elements {
        match section {
            Ast::Object(section) => reader.section(section.properties),
            other => reader.problem(range_of(&other), ProblemKind::SectionNotAnObject),
        }
    }
}

struct Reader<'a> {
    text: &'a str,
    file: &'static str,
    source: Source,
    loaded: &'a mut Loaded,
}

impl Reader<'_> {
    fn problem(&mut self, range: Range, kind: ProblemKind) {
        self.loaded.problems.push(Problem { file: self.file, place: Some(Place::at(self.text, range.start)), kind });
    }

    fn section(&mut self, properties: Vec<ObjectProp<'_>>) {
        let mut section_context = None;
        let mut rows = None;

        for property in properties {
            match (property.name.as_str(), property.value) {
                ("context", Ast::StringLit(literal)) => {
                    let written = literal.value.trim().to_string();
                    match context::check(&written) {
                        Ok(names) => {
                            for name in names {
                                if context::CONTEXTS.contains(&name.as_str()) {
                                    continue;
                                }
                                // A name that is nothing like one of ours
                                // belongs to the widget library or is a
                                // predicate key (`os`, `mode`).
                                if let Some(near) = nearest(&name, context::CONTEXTS.iter().copied()) {
                                    self.problem(
                                        literal.range,
                                        ProblemKind::UnknownContext { name, near: near.to_string() },
                                    );
                                }
                            }
                            section_context = Some(written);
                        }
                        Err(error) => {
                            // A section whose condition is unreadable is
                            // dropped whole: binding its keys everywhere would
                            // be worse than binding them nowhere.
                            self.problem(literal.range, ProblemKind::BadContext { error });
                            return;
                        }
                    }
                }
                ("context", other) => {
                    self.problem(range_of(&other), ProblemKind::ContextNotAString);
                    return;
                }
                ("bindings", Ast::Object(object)) => rows = Some(object.properties),
                ("bindings", other) => self.problem(range_of(&other), ProblemKind::RowsNotAnObject),
                (unknown, _) => {
                    self.problem(property.range, ProblemKind::UnknownSectionField { field: unknown.to_string() })
                }
            }
        }

        for row in rows.unwrap_or_default() {
            self.row(row, section_context.clone());
        }
    }

    fn row(&mut self, property: ObjectProp<'_>, section_context: Option<String>) {
        let written = property.name.as_str().to_string();
        let keystrokes = match keystroke::canonical(&written, self.loaded.platform) {
            Ok(keystrokes) => keystrokes,
            Err(error) => {
                self.problem(property.range, ProblemKind::BadKeystroke { written, error });
                return;
            }
        };

        // `"ctrl-x": null` unbinds. It has to be a value rather than a section
        // of its own: people reach for it while reading the line they want gone.
        let (command, args) = match &property.value {
            Ast::NullKeyword(_) => (None, None),
            Ast::StringLit(name) => (Some(name.value.to_string()), None),
            Ast::Array(array) => {
                let mut elements = array.elements.iter();
                let (Some(Ast::StringLit(name)), argument, None) = (elements.next(), elements.next(), elements.next())
                else {
                    self.problem(array.range, ProblemKind::BadBinding);
                    return;
                };
                let args = argument.map(|value| {
                    let range = range_of(value);
                    jsonc_parser::parse_to_serde_value::<Option<Value>>(
                        &self.text[range.start..range.end],
                        &ParseOptions::default(),
                    )
                    .ok()
                    .flatten()
                    .unwrap_or(Value::Null)
                });
                (Some(name.value.to_string()), args)
            }
            other => {
                self.problem(range_of(other), ProblemKind::BadBinding);
                return;
            }
        };

        if let Some(name) = &command {
            let Some(spec) = registry::command(name) else {
                let near = nearest(name, registry::COMMANDS.iter().map(|spec| spec.id));
                self.problem(
                    range_of(&property.value),
                    ProblemKind::UnknownCommand { name: name.clone(), near: near.map(str::to_string) },
                );
                return;
            };
            if let Err(error) = registry::check_args(spec, args.as_ref()) {
                self.problem(range_of(&property.value), ProblemKind::BadArgument { command: name.clone(), error });
                return;
            }
            if name == "terminal::SendKeystroke"
                && let Some(Value::String(sent)) = &args
                && let Err(error) = keystroke::canonical(sent, self.loaded.platform)
            {
                self.problem(range_of(&property.value), ProblemKind::BadKeystroke { written: sent.clone(), error });
                return;
            }
        }

        self.loaded.bindings.push(Binding {
            keystrokes,
            written,
            command,
            args,
            context: section_context,
            source: self.source,
            place: Place::at(self.text, property.range.start),
        });
    }
}

/// One key written twice in one context of one file (K13): neither row is an
/// override of the other — somebody wrote a key twice, and only the later row
/// does anything. That is GPUI's rule for equal contexts (`bindings_for_input`:
/// at equal depth the one added last), so this only names what already happens.
///
/// A `null` after a row is the person saying "not this one", so a row with a
/// `null` below it in its group lost on purpose. Rows in different contexts do
/// not compete here at all: which one applies depends on the focus, and a
/// global key next to a `Terminal` one is the design working. Contexts are
/// compared as written, whitespace aside; `A && B` and `B && A` count as two.
fn bound_twice(loaded: &mut Loaded) {
    let mut problems = Vec::new();
    for (index, winner) in loaded.bindings.iter().enumerate() {
        let Some(winning) = &winner.command else {
            continue;
        };
        let same_group = |other: &Binding| {
            other.source == winner.source
                && other.keystrokes == winner.keystrokes
                && other.context.as_deref().map(context::normalise) == winner.context.as_deref().map(context::normalise)
        };
        // Only the last row of a group speaks for it.
        if loaded.bindings[index + 1..].iter().any(same_group) {
            continue;
        }
        let earlier: Vec<&Binding> = loaded.bindings[..index].iter().filter(|other| same_group(other)).collect();
        // Everything before the last `null` of the group was dismissed.
        let live = earlier.iter().rposition(|other| other.command.is_none()).map_or(0, |last_null| last_null + 1);
        for loser in &earlier[live..] {
            let Some(losing) = &loser.command else {
                continue;
            };
            if losing == winning && loser.args == winner.args {
                continue;
            }
            problems.push(Problem {
                file: winner.source.file(loaded.platform),
                place: Some(winner.place),
                kind: ProblemKind::BoundTwice {
                    keystrokes: winner.written.clone(),
                    winner: winning.clone(),
                    loser: losing.clone(),
                },
            });
        }
    }
    loaded.problems.extend(problems);
}

fn range_of(value: &Ast<'_>) -> Range {
    match value {
        Ast::StringLit(node) => node.range,
        Ast::NumberLit(node) => node.range,
        Ast::BooleanLit(node) => node.range,
        Ast::Object(node) => node.range,
        Ast::Array(node) => node.range,
        Ast::NullKeyword(node) => node.range,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Windows layer is Linux's and `ctrl-v` to paste (plan/windows.md):
    /// a binding added to one file and forgotten in the other fails here.
    #[test]
    fn the_windows_layer_is_linuxs_and_ctrl_v() {
        let rows = |platform| -> Vec<(String, Option<String>, Option<String>)> {
            load(platform, None)
                .bindings
                .into_iter()
                .filter(|binding| binding.source == Source::Platform)
                .map(|binding| (binding.keystrokes, binding.command, binding.context))
                .collect()
        };
        let mut windows = rows(Platform::Windows);
        let paste = ("ctrl-v".to_string(), Some("terminal::Paste".to_string()), Some("Terminal".to_string()));
        assert!(windows.contains(&paste), "{windows:?}");
        windows.retain(|row| *row != paste);
        assert_eq!(windows, rows(Platform::Linux));
        assert!(load(Platform::Windows, None).problems.is_empty());
    }
}
