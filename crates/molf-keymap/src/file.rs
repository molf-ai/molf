//! Reading a keymap file into bindings — and saying precisely what is wrong
//! with the parts that could not be read.
//!
//! Two properties are worth more than the code that buys them:
//!
//!   * **a broken line never breaks the file.** Everything that parses is
//!     bound; everything that does not becomes a problem with a place and a
//!     sentence. A keymap is the file a person edits while the application is
//!     running, and "your file is invalid, no shortcuts for you" is the worst
//!     possible answer to a typo;
//!   * **a problem knows where it is.** Zed gave up line and column here on
//!     purpose (`crates/settings/src/keymap_file.rs:94`), because serde loses
//!     them. Parsing the file as a syntax tree keeps them for free.

use std::rc::Rc;

use gpui::{App, KeyBinding, KeyBindingContextPredicate, SharedString};
use jsonc_parser::{
    ParseOptions,
    ast::{ObjectProp, Value},
};

use crate::commands::Commands;

/// Where a binding came from. The number is what GPUI compares: **smaller wins**
/// (`gpui/src/keymap.rs:196`), and a `null` only silences sources at or below
/// its own level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    /// The file the user edits. Nothing outranks it.
    User = 0,
    /// Keys a plugin asked for in its manifest.
    Plugin = 1,
    /// Shipped defaults for this operating system. A separate layer rather than
    /// a condition inside one file, because the difference between platforms is
    /// rarely just a modifier: on macOS people expect `cmd-d` to split a pane
    /// because iTerm2 taught them that, while on Linux the same habit is
    /// `ctrl-shift` from GNOME Terminal.
    Platform = 2,
    /// Shipped defaults that are the same everywhere.
    Default = 3,
}

impl Layer {
    /// What to show a person asking where a key came from — the same question
    /// VSCode answers with "Default"/"User" next to every binding.
    pub fn name(self) -> &'static str {
        match self {
            Layer::User => "user",
            Layer::Plugin => "plugin",
            Layer::Platform => "platform default",
            Layer::Default => "default",
        }
    }
}

/// Which set of shipped defaults to read. A value rather than `cfg!`, so both
/// can be loaded and tested on one machine — otherwise the macOS defaults are
/// only ever exercised on macOS, which is how they rot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Macos,
    Linux,
    Windows,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::Macos
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}

/// Something in the file that could not be turned into a binding.
#[derive(Debug, Clone)]
pub struct Problem {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.column, self.message)
    }
}

#[derive(Debug, Default)]
pub struct Loaded {
    pub bindings: Vec<KeyBinding>,
    pub problems: Vec<Problem>,
    /// The same bindings in a form a person can be shown: which key runs which
    /// command, and which file said so. This is what answers "why is ctrl-p
    /// doing that" without making anyone re-read four files.
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub keystrokes: String,
    pub command: String,
    pub context: Option<String>,
    pub layer: Layer,
}

/// Parse one keymap file.
///
/// The shape is Zed's — sections of `{ "context": ..., "bindings": {...} }` —
/// because grouping by context is what keeps the file readable once there are
/// more than a dozen keys. VSCode's flat list of records repeats the condition
/// on every line.
pub fn load(text: &str, layer: Layer, commands: &Commands, cx: &App) -> Loaded {
    let mut loaded = Loaded::default();

    let root = match jsonc_parser::parse_to_ast(
        text,
        &Default::default(),
        &ParseOptions::default(),
    ) {
        Ok(parsed) => parsed.value,
        Err(error) => {
            loaded.problems.push(Problem {
                line: error.line_display(),
                column: error.column_display(),
                message: error.kind().to_string(),
            });
            return loaded;
        }
    };

    let Some(Value::Array(sections)) = root else {
        loaded.problems.push(Problem {
            line: 1,
            column: 1,
            message: "a keymap is an array of sections".to_string(),
        });
        return loaded;
    };

    for section in sections.elements {
        let Value::Object(section) = section else {
            loaded.problems.push(problem_at(text, range_of(&section), "a section is an object"));
            continue;
        };

        let mut predicate = None;
        let mut bindings = None;

        for property in section.properties {
            match property.name.as_str() {
                "context" => match &property.value {
                    Value::StringLit(source) => {
                        match KeyBindingContextPredicate::parse(source.value.as_ref()) {
                            Ok(parsed) => predicate = Some(Rc::new(parsed)),
                            Err(error) => {
                                loaded.problems.push(problem_at(
                                    text,
                                    source.range,
                                    &format!("context: {error}"),
                                ));
                                // A section whose condition is unreadable is
                                // dropped whole: binding its keys everywhere
                                // would be worse than binding them nowhere.
                                bindings = None;
                                break;
                            }
                        }
                    }
                    other => loaded.problems.push(problem_at(
                        text,
                        range_of(other),
                        "context must be a string",
                    )),
                },
                "bindings" => match property.value {
                    Value::Object(object) => bindings = Some(object),
                    ref other => loaded.problems.push(problem_at(
                        text,
                        range_of(other),
                        "bindings must be an object",
                    )),
                },
                unknown => loaded.problems.push(problem_at(
                    text,
                    property.range,
                    &format!("unknown field `{unknown}` in a section"),
                )),
            }
        }

        let Some(bindings) = bindings else { continue };
        for binding in bindings.properties {
            load_binding(text, binding, predicate.clone(), layer, commands, cx, &mut loaded);
        }
    }

    loaded
}

fn load_binding(
    text: &str,
    property: ObjectProp<'_>,
    predicate: Option<Rc<KeyBindingContextPredicate>>,
    layer: Layer,
    commands: &Commands,
    cx: &App,
    loaded: &mut Loaded,
) {
    let keystrokes = property.name.as_str().to_string();

    // `"ctrl-x": null` unbinds. It is the same spelling as Zed's and VSCode's
    // `-command`, and it has to be a value rather than a separate section:
    // people reach for it while reading the line they want gone.
    let (name, arguments) = match &property.value {
        Value::NullKeyword(_) => ("zed::NoAction".to_string(), None),
        Value::StringLit(name) => (name.value.to_string(), None),
        Value::Array(array) => {
            let mut elements = array.elements.iter();
            let Some(Value::StringLit(name)) = elements.next() else {
                loaded.problems.push(problem_at(
                    text,
                    array.range,
                    "the first element must be the command name",
                ));
                return;
            };
            let arguments = elements.next().map(|value| {
                let range = range_of(value);
                jsonc_parser::parse_to_serde_value(&text[range.start..range.end], &ParseOptions::default())
                    .ok()
                    .flatten()
                    .unwrap_or(serde_json::Value::Null)
            });
            (name.value.to_string(), arguments)
        }
        other => {
            loaded.problems.push(problem_at(
                text,
                range_of(other),
                "a binding is a command name, `[name, arguments]`, or null",
            ));
            return;
        }
    };

    let action = match commands.build(cx, &name, arguments) {
        Ok(action) => action,
        Err(error) => {
            let hint = nearest(&name, commands)
                .map(|near| format!(", did you mean `{near}`?"))
                .unwrap_or_default();
            loaded.problems.push(problem_at(
                text,
                range_of(&property.value),
                &format!("{error}{hint}"),
            ));
            return;
        }
    };

    let action_input = match &property.value {
        Value::Array(array) => array.elements.get(1).map(|value| {
            let range = range_of(value);
            SharedString::from(text[range.start..range.end].to_string())
        }),
        _ => None,
    };

    match KeyBinding::load(
        &keystrokes,
        action,
        predicate.clone(),
        false,
        action_input,
        cx.keyboard_mapper().as_ref(),
    ) {
        Ok(binding) => {
            loaded.entries.push(Entry {
                keystrokes: keystrokes.clone(),
                command: name.clone(),
                context: predicate.as_ref().map(|predicate| format!("{predicate:?}")),
                layer,
            });
            loaded
                .bindings
                .push(binding.with_meta(gpui::KeyBindingMetaIndex(layer as u32)))
        }
        Err(error) => loaded.problems.push(problem_at(
            text,
            property.range,
            &format!("`{keystrokes}` is not a key: {error}"),
        )),
    }
}

/// The cheapest useful hint: a command whose tail matches, or whose name shares
/// a long prefix. Enough to catch `workspace::SplitRigth`, and it costs one
/// pass over names that already sit in memory.
fn nearest<'a>(name: &str, commands: &'a Commands) -> Option<&'a str> {
    let tail = name.rsplit("::").next().unwrap_or(name).to_lowercase();
    commands
        .names()
        .map(|candidate| {
            let candidate_tail = candidate.rsplit("::").next().unwrap_or(candidate).to_lowercase();
            let shared = candidate_tail
                .chars()
                .zip(tail.chars())
                .take_while(|(a, b)| a == b)
                .count();
            (shared, candidate)
        })
        .filter(|(shared, _)| *shared >= 3)
        .max_by_key(|(shared, _)| *shared)
        .map(|(_, candidate)| candidate)
}

fn range_of(value: &Value<'_>) -> jsonc_parser::common::Range {
    match value {
        Value::StringLit(v) => v.range,
        Value::NumberLit(v) => v.range,
        Value::BooleanLit(v) => v.range,
        Value::Object(v) => v.range,
        Value::Array(v) => v.range,
        Value::NullKeyword(v) => v.range,
    }
}

fn problem_at(text: &str, range: jsonc_parser::common::Range, message: &str) -> Problem {
    let (line, column) = line_and_column(text, range.start);
    Problem { line, column, message: message.to_string() }
}

fn line_and_column(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(1, |last| last.chars().count() + 1);
    (line, column)
}
