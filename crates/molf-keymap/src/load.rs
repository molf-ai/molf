//! Reading the four layers into bindings — and saying precisely what is wrong
//! with the parts that could not be read (K1, K2, K4, K13).
//!
//! Two properties are worth more than the code that buys them:
//!
//!   * **a broken row never breaks the file.** Everything that parses is
//!     bound; everything that does not becomes a problem with a place and a
//!     sentence. A keymap is the file a person edits while the application is
//!     running, and "your file is invalid, no shortcuts for you" is the worst
//!     possible answer to a typo;
//!   * **a problem knows where it is.** Zed gave up line and column here on
//!     purpose (`crates/settings/src/keymap_file.rs:94`), because serde loses
//!     them. Reading the file as a syntax tree keeps them for free.
//!
//! Nothing here touches GPUI. The result is data: the keymap window and the
//! palette read it as is, and `install` hands it to GPUI.

use std::collections::BTreeMap;

use jsonc_parser::{
    ParseOptions,
    ast::{ObjectProp, Value as Ast},
    common::Range,
};
use molf_settings::{Platform, load::line_and_column};
use serde_json::Value;

use crate::{context, keystroke, registry};

pub const DEFAULT_KEYMAP: &str = include_str!("../keymaps/default.json");
pub const DEFAULT_KEYMAP_LINUX: &str = include_str!("../keymaps/default-linux.json");
pub const DEFAULT_KEYMAP_MACOS: &str = include_str!("../keymaps/default-macos.json");

/// The name of the person's file, as problems and sources call it.
pub const USER_FILE: &str = "keymap.json";

/// Which layer a binding came from (K2). Later is stronger, and the order is
/// the whole priority rule — the same choice VSCode and Zed make. No weights,
/// no numbers in the file, nothing to reason about beyond "mine wins".
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Source {
    /// `default.json`: the same everywhere.
    Default,
    /// `default-linux.json` or `default-macos.json`. A layer rather than a
    /// condition inside one file, because platforms rarely differ by a
    /// modifier alone: macOS expects `cmd-d` to split because iTerm2 taught
    /// that, Linux expects `ctrl-shift` from GNOME Terminal.
    Platform,
    /// A key a plugin asked for in its manifest, by plugin id. Phase 2 (K11):
    /// nothing produces this layer yet, but its place in the order is fixed —
    /// above what ships, below the person.
    Plugin(String),
    /// The person's `keymap.json`. Nothing outranks it.
    User,
}

impl Source {
    /// Position in the order of application; higher is stronger.
    pub fn rank(&self) -> u32 {
        match self {
            Source::Default => 0,
            Source::Platform => 1,
            Source::Plugin(_) => 2,
            Source::User => 3,
        }
    }

    /// Whether the binding ships in the binary. The keymap window shows both
    /// shipped layers as one source, "platform default" (K2).
    pub fn is_shipped(&self) -> bool {
        matches!(self, Source::Default | Source::Platform)
    }
}

/// What became of a binding once every layer was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// This is what the key does in this context.
    Active,
    /// A later binding of the same key took over.
    Overridden,
    /// A later `null` took the key away.
    Unbound,
}

/// One row of a keymap file.
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    /// Canonical spelling (`keystroke::canonical`): what is compared and shown.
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
    pub line: u32,
    pub column: u32,
    pub status: Status,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemKind {
    /// The file is not JSONC, or not the `{ "bindings": [...] }` shape of K1.
    Syntax,
    /// A section or a row is not shaped like one.
    Shape,
    UnknownCommand,
    BadArguments,
    BadKeystroke,
    BadContext,
    /// Two rows of one file want one key in one context (K13).
    Conflict,
    /// GPUI refused something this crate accepted. Reported by `install`.
    Rejected,
}

/// Something in a keymap file that could not be turned into a binding, or
/// should not have been written. Counted together with the settings' problems.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub kind: ProblemKind,
    /// `keymap.json`, `default.json`, …
    pub file: String,
    pub line: u32,
    pub column: u32,
    /// English, for a developer and for the log (L5).
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}",
            self.file, self.line, self.column, self.message
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    /// Both rows are in the same file, so neither is an override of the other:
    /// somebody wrote one key twice. Also a `Problem`.
    SameSource,
    /// A stronger layer gave the key to a different command. Legitimate — it
    /// is what layers are for — so not a problem; but the command that lost
    /// its key did so without a word, and the keymap window says the word.
    Override,
}

/// One key, one context, more than one command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub kind: ConflictKind,
    pub keystrokes: String,
    /// Indices into `Loaded::bindings`.
    pub winner: usize,
    pub losers: Vec<usize>,
}

/// All four layers, read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Loaded {
    /// In the order of application: weakest layer first, file order within.
    pub bindings: Vec<Binding>,
    pub problems: Vec<Problem>,
    pub conflicts: Vec<Conflict>,
}

impl Loaded {
    /// The keys that run this command right now, strongest first — what the
    /// palette shows next to a name. `args` of `None` matches any arguments.
    pub fn keys_for<'a>(
        &'a self,
        command: &'a str,
        args: Option<&'a Value>,
    ) -> impl Iterator<Item = &'a Binding> {
        self.bindings.iter().rev().filter(move |binding| {
            binding.status == Status::Active
                && binding.command.as_deref() == Some(command)
                && (args.is_none() || binding.args.as_ref() == args)
        })
    }

    /// What holds this key in this context right now. The keymap window asks
    /// before it writes, to say "also bound to …" while the person can still
    /// pick another key.
    pub fn holders<'a>(
        &'a self,
        keystrokes: &str,
        context: Option<&str>,
        platform: Platform,
    ) -> Vec<&'a Binding> {
        let Ok(keystrokes) = keystroke::canonical(keystrokes, platform) else {
            return Vec::new();
        };
        let context = context.map(context::normalise);
        self.bindings
            .iter()
            .filter(|binding| {
                binding.status == Status::Active
                    && binding.command.is_some()
                    && binding.keystrokes == keystrokes
                    && binding.context.as_deref().map(context::normalise) == context
            })
            .collect()
    }

    /// The conflicts a binding takes part in, as winner or loser.
    pub fn conflicts_of(&self, index: usize) -> impl Iterator<Item = &Conflict> {
        self.conflicts
            .iter()
            .filter(move |conflict| conflict.winner == index || conflict.losers.contains(&index))
    }
}

/// Read the shipped layers for `platform` and the person's file over them.
///
/// `user` is the text of `keymap.json`, or `None` if there is no file. This is
/// all a live reload is (K3): the four layers are re-read from scratch, which
/// costs well under a millisecond, and the result replaces the old one.
pub fn load(platform: Platform, user: Option<&str>) -> Loaded {
    load_layers(platform, &[], user)
}

/// A plugin's wishes, in the file format, by plugin id. Phase 2.
pub(crate) struct PluginLayer<'a> {
    pub id: &'a str,
    pub text: &'a str,
}

pub(crate) fn load_layers(
    platform: Platform,
    plugins: &[PluginLayer<'_>],
    user: Option<&str>,
) -> Loaded {
    let (platform_file, platform_text) = match platform {
        Platform::Linux => ("default-linux.json", DEFAULT_KEYMAP_LINUX),
        Platform::MacOs => ("default-macos.json", DEFAULT_KEYMAP_MACOS),
    };

    let mut loaded = Loaded::default();
    read_file(
        DEFAULT_KEYMAP,
        "default.json",
        Source::Default,
        platform,
        &mut loaded,
    );
    read_file(
        platform_text,
        platform_file,
        Source::Platform,
        platform,
        &mut loaded,
    );
    for plugin in plugins {
        let source = Source::Plugin(plugin.id.to_string());
        read_file(plugin.text, plugin.id, source, platform, &mut loaded);
    }
    if let Some(user) = user {
        read_file(user, USER_FILE, Source::User, platform, &mut loaded);
    }

    resolve(&mut loaded, platform_file);
    loaded
}

/// Only the syntax: is this text a keymap file at all. What `Keymap` uses to
/// decide whether to keep the last valid text instead.
pub(crate) fn syntax_problem(text: &str) -> Option<Problem> {
    let mut scratch = Loaded::default();
    read_file(text, USER_FILE, Source::User, Platform::Linux, &mut scratch);
    scratch
        .problems
        .into_iter()
        .find(|problem| problem.kind == ProblemKind::Syntax)
}

fn read_file(text: &str, file: &str, source: Source, platform: Platform, loaded: &mut Loaded) {
    let mut reader = Reader {
        text,
        file,
        source,
        platform,
        loaded,
    };

    let root = match jsonc_parser::parse_to_ast(text, &Default::default(), &ParseOptions::default())
    {
        Ok(parsed) => parsed.value,
        Err(error) => {
            reader.loaded.problems.push(Problem {
                kind: ProblemKind::Syntax,
                file: file.to_string(),
                line: error.line_display() as u32,
                column: error.column_display() as u32,
                message: error.kind().to_string(),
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
                    ("bindings", other) => {
                        reader.problem(
                            ProblemKind::Syntax,
                            range_of(&other),
                            "`bindings` is an array of sections",
                        );
                    }
                    (unknown, _) => reader.problem(
                        ProblemKind::Shape,
                        property.range,
                        &format!(
                            "unknown field `{unknown}`; a keymap has `$schema` and `bindings`"
                        ),
                    ),
                }
            }
            match sections {
                Some(sections) => sections,
                None => return,
            }
        }
        Some(other) => {
            // The research spike's format was a root array. It was never
            // released, so there is nothing to migrate — only a sentence that
            // says what the shape is now.
            reader.problem(
                ProblemKind::Syntax,
                range_of(&other),
                "a keymap is an object: { \"$schema\": …, \"bindings\": [ … ] }",
            );
            return;
        }
    };

    for section in sections.elements {
        match section {
            Ast::Object(section) => reader.section(section.properties),
            other => reader.problem(
                ProblemKind::Shape,
                range_of(&other),
                "a section is an object",
            ),
        }
    }
}

struct Reader<'a> {
    text: &'a str,
    file: &'a str,
    source: Source,
    platform: Platform,
    loaded: &'a mut Loaded,
}

impl Reader<'_> {
    fn problem(&mut self, kind: ProblemKind, range: Range, message: &str) {
        let (line, column) = line_and_column(self.text, range.start);
        self.loaded.problems.push(Problem {
            kind,
            file: self.file.to_string(),
            line,
            column,
            message: message.to_string(),
        });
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
                            for name in &names {
                                if let Some(near) = near_context(name) {
                                    self.problem(
                                        ProblemKind::BadContext,
                                        literal.range,
                                        &format!(
                                            "there is no context `{name}`, did you mean `{near}`?"
                                        ),
                                    );
                                }
                            }
                            section_context = Some(written);
                        }
                        Err(error) => {
                            // A section whose condition is unreadable is
                            // dropped whole: binding its keys everywhere would
                            // be worse than binding them nowhere.
                            self.problem(
                                ProblemKind::BadContext,
                                literal.range,
                                &format!("context: {error}"),
                            );
                            return;
                        }
                    }
                }
                ("context", other) => {
                    self.problem(
                        ProblemKind::BadContext,
                        range_of(&other),
                        "context is a string",
                    );
                    return;
                }
                ("bindings", Ast::Object(object)) => rows = Some(object.properties),
                ("bindings", other) => {
                    self.problem(
                        ProblemKind::Shape,
                        range_of(&other),
                        "`bindings` of a section is an object",
                    );
                }
                (unknown, _) => self.problem(
                    ProblemKind::Shape,
                    property.range,
                    &format!("unknown field `{unknown}`; a section has `context` and `bindings`"),
                ),
            }
        }

        for row in rows.unwrap_or_default() {
            self.row(row, section_context.clone());
        }
    }

    fn row(&mut self, property: ObjectProp<'_>, section_context: Option<String>) {
        let written = property.name.as_str().to_string();
        let keystrokes = match keystroke::canonical(&written, self.platform) {
            Ok(keystrokes) => keystrokes,
            Err(error) => {
                self.problem(
                    ProblemKind::BadKeystroke,
                    property.range,
                    &format!("`{written}`: {error}"),
                );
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
                let Some(Ast::StringLit(name)) = elements.next() else {
                    self.problem(
                        ProblemKind::Shape,
                        array.range,
                        "the first element is the command name",
                    );
                    return;
                };
                let args = elements.next().map(|value| {
                    let range = range_of(value);
                    jsonc_parser::parse_to_serde_value::<Option<Value>>(
                        &self.text[range.start..range.end],
                        &ParseOptions::default(),
                    )
                    .ok()
                    .flatten()
                    .unwrap_or(Value::Null)
                });
                if elements.next().is_some() {
                    self.problem(
                        ProblemKind::Shape,
                        array.range,
                        "a binding is [name] or [name, argument]",
                    );
                    return;
                }
                (Some(name.value.to_string()), args)
            }
            other => {
                self.problem(
                    ProblemKind::Shape,
                    range_of(other),
                    "a binding is a command name, [name, argument], or null",
                );
                return;
            }
        };

        if let Some(name) = &command {
            let Some(spec) = registry::command(name) else {
                let hint = nearest_command(name)
                    .map(|near| format!(", did you mean `{near}`?"))
                    .unwrap_or_default();
                self.problem(
                    ProblemKind::UnknownCommand,
                    range_of(&property.value),
                    &format!("there is no command `{name}`{hint}"),
                );
                return;
            };
            if let Err(error) = registry::check_args(spec, args.as_ref()) {
                self.problem(ProblemKind::BadArguments, range_of(&property.value), &error);
                return;
            }
            if name == "terminal::SendKeystroke"
                && let Some(Value::String(sent)) = &args
                && let Err(error) = keystroke::canonical(sent, self.platform)
            {
                self.problem(
                    ProblemKind::BadKeystroke,
                    range_of(&property.value),
                    &format!("`{sent}`: {error}"),
                );
                return;
            }
        }

        let (line, column) = line_and_column(self.text, property.range.start);
        self.loaded.bindings.push(Binding {
            keystrokes,
            written,
            command,
            args,
            context: section_context,
            source: self.source.clone(),
            line,
            column,
            status: Status::Active,
        });
    }
}

/// Decide what became of every binding, and who collided with whom.
///
/// The rule is GPUI's (`gpui/src/keymap.rs`, `bindings_for_input`): among the
/// bindings of a key that match the focus path, the deepest context wins, and
/// at equal depth the one added last. A binding *without* a context counts as
/// the deepest there is. So a later binding takes the key from an earlier one
/// if it has the same context or none — and a binding in another context does
/// not compete at all: `ctrl-shift-t` for the projects list next to a global
/// `ctrl-shift-t` is the design working, not a conflict.
fn resolve(loaded: &mut Loaded, platform_file: &str) {
    let mut by_key: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, binding) in loaded.bindings.iter().enumerate() {
        by_key
            .entry(binding.keystrokes.as_str())
            .or_default()
            .push(index);
    }

    let covers = |later: &Binding, earlier: &Binding| match (&later.context, &earlier.context) {
        (None, _) => true,
        (Some(later), Some(earlier)) => context::normalise(later) == context::normalise(earlier),
        (Some(_), None) => false,
    };

    let mut statuses = Vec::new();
    let mut conflicts: Vec<Conflict> = Vec::new();
    for indices in by_key.values() {
        for (position, &index) in indices.iter().enumerate() {
            let binding = &loaded.bindings[index];
            let later: Vec<usize> = indices[position + 1..]
                .iter()
                .copied()
                .filter(|&other| covers(&loaded.bindings[other], binding))
                .collect();
            let Some(&last) = later.last() else { continue };
            let winner = &loaded.bindings[last];
            statuses.push((
                index,
                if winner.command.is_some() {
                    Status::Overridden
                } else {
                    Status::Unbound
                },
            ));

            // A `null` anywhere above is the person saying "not this one":
            // what loses its key after that was told to.
            let dismissed = later
                .iter()
                .any(|&other| loaded.bindings[other].command.is_none());
            let same_action = winner.command == binding.command && winner.args == binding.args;
            if binding.command.is_none() || winner.command.is_none() || dismissed || same_action {
                continue;
            }

            let kind = if winner.source == binding.source {
                ConflictKind::SameSource
            } else {
                ConflictKind::Override
            };
            match conflicts
                .iter_mut()
                .find(|conflict| conflict.winner == last && conflict.kind == kind)
            {
                Some(conflict) => conflict.losers.push(index),
                None => conflicts.push(Conflict {
                    kind,
                    keystrokes: binding.keystrokes.clone(),
                    winner: last,
                    losers: vec![index],
                }),
            }
        }
    }

    for (index, status) in statuses {
        loaded.bindings[index].status = status;
    }

    for conflict in &conflicts {
        if conflict.kind != ConflictKind::SameSource {
            continue;
        }
        let winner = &loaded.bindings[conflict.winner];
        let name = |binding: &Binding| binding.command.clone().unwrap_or_default();
        let losers: Vec<String> = conflict
            .losers
            .iter()
            .map(|&index| format!("`{}`", name(&loaded.bindings[index])))
            .collect();
        loaded.problems.push(Problem {
            kind: ProblemKind::Conflict,
            file: match &winner.source {
                Source::Default => "default.json".to_string(),
                Source::Platform => platform_file.to_string(),
                Source::Plugin(id) => id.clone(),
                Source::User => USER_FILE.to_string(),
            },
            line: winner.line,
            column: winner.column,
            message: format!(
                "`{}` is bound more than once in the same context: `{}` wins over {}",
                winner.written,
                name(winner),
                losers.join(", ")
            ),
        });
    }
    loaded.conflicts = conflicts;
}

/// `workspace::SplitRigth` → `workspace::SplitRight`. A wrong namespace with
/// the right name is caught too: the distance is over the whole identifier,
/// and a namespace is short.
fn nearest_command(name: &str) -> Option<&'static str> {
    registry::COMMANDS
        .iter()
        .map(|spec| {
            (
                strsim::damerau_levenshtein(&name.to_lowercase(), &spec.id.to_lowercase()),
                spec.id,
            )
        })
        .filter(|(distance, id)| *distance <= (id.len() / 4).max(2))
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, id)| id)
}

/// A name that is almost a context of ours is a typo; a name that is nothing
/// like one belongs to the widget library or to a predicate key (`os`, `mode`).
fn near_context(name: &str) -> Option<&'static str> {
    if context::CONTEXTS.contains(&name) {
        return None;
    }
    context::CONTEXTS.iter().copied().find(|known| {
        let distance = strsim::damerau_levenshtein(&name.to_lowercase(), &known.to_lowercase());
        distance <= 2 && name.len() > 4
    })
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
