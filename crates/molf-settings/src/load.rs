//! From two layers of text to one validated configuration (S3–S5, S7).
//!
//! Merging happens on JSON values, typing happens after the merge. That order
//! is what lets one bad key lose only itself: the merged tree can be repaired
//! key by key until the type accepts it, and every repair is a problem with a
//! place in the person's file.

use jsonc_parser::{ParseOptions, ast, common::Range};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use serde_path_to_error::Segment;

use crate::{Document, document, tree};

/// Which layer a value came from (S4). There is no project layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Default,
    User,
}

/// What kind of trouble, so an interface can pick a catalogue message without
/// parsing `message` (L5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    /// The file is not JSONC. The whole layer is not applied.
    Syntax,
    /// A value of the wrong type, out of range, or breaking an invariant. The
    /// key — or its dependent set — keeps its last valid value.
    Value,
    /// A key inside a known section that nothing reads. Kept in the file,
    /// applied to nothing.
    UnknownKey,
    /// The file exists and could not be read.
    Read,
}

/// Something wrong with the person's file, with enough detail to fix it
/// without searching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub kind: ProblemKind,
    /// The dotted key the problem is about, when it is about one.
    #[serde(default)]
    pub key: Option<String>,
    /// 1-based; 0 when the problem has no place in the text.
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub column: u32,
    /// English, for a developer and for the log. Never parsed, never a key.
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.column, self.message)
    }
}

/// What a client of the settings sees (PR17): values, where they came from,
/// what is wrong, and the revision an edit has to name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Names the content of the file this was read from; see `file::revision_of`.
    pub revision: String,
    /// Effective values: the defaults with the valid part of the file on top.
    pub values: Value,
    /// Dotted keys the person's file sets. Everything else is a default.
    pub overridden: Vec<String>,
    pub problems: Vec<Problem>,
    /// Where the file lives, for "Open settings.json".
    pub path: String,
}

impl Snapshot {
    pub fn source_of(&self, key: &str) -> Source {
        let inside = |overridden: &String| {
            overridden == key
                || overridden
                    .strip_prefix(key)
                    .is_some_and(|rest| rest.starts_with('.'))
        };
        if self.overridden.iter().any(inside) {
            Source::User
        } else {
            Source::Default
        }
    }
}

/// The user layer as a tree. An empty file is an empty layer, not an error: it
/// is what a person gets from `touch settings.json`.
pub(crate) fn parse_layer(text: &str) -> Result<Value, Problem> {
    match jsonc_parser::parse_to_serde_value::<Option<Value>>(text, &ParseOptions::default()) {
        Ok(None) => Ok(Value::Object(Map::new())),
        Ok(Some(value)) if value.is_object() => Ok(value),
        Ok(Some(_)) => Err(Problem {
            kind: ProblemKind::Syntax,
            key: None,
            line: 1,
            column: 1,
            message: "the root of a settings file is an object".to_string(),
        }),
        Err(error) => Err(Problem {
            kind: ProblemKind::Syntax,
            key: None,
            line: error.line_display() as u32,
            column: error.column_display() as u32,
            message: error.kind().to_string(),
        }),
    }
}

pub(crate) struct Settled<T> {
    pub typed: T,
    pub effective: Value,
    pub problems: Vec<Problem>,
}

/// Merge `user` over `defaults` and repair the result until `T` accepts it.
///
/// A rejected key takes its value from `last_valid` — the effective tree of
/// the previous successful load — and on the first load from the defaults
/// (S5). It is never reset to a section-wide `Default`, and the keys around it
/// still apply.
pub(crate) fn settle<T: Document>(
    defaults: &Value,
    user: &Value,
    user_text: &str,
    last_valid: Option<&Value>,
) -> Settled<T> {
    let mut effective = defaults.clone();
    tree::merge(&mut effective, user);

    let mut problems = unknown_keys::<T>(user, user_text);
    let mut rejected: Vec<String> = Vec::new();

    // Each round rejects at least one key it has not rejected before, and a
    // key rejected twice goes to the built-in default, which is valid by
    // test; so the loop ends. The bound is for the case this reasoning missed.
    for _ in 0..256 {
        let (keys, message): (Vec<String>, String) =
            match serde_path_to_error::deserialize::<_, T>(effective.clone()) {
                Err(error) => (
                    vec![known_prefix(defaults, error.path())],
                    error.inner().to_string(),
                ),
                Ok(typed) => match first_broken_rule(&typed) {
                    Some(broken) => broken,
                    None => {
                        // In the order of the file, which is the order a
                        // person fixes them in; problems without a place last.
                        problems.sort_by_key(|problem| {
                            (problem.line == 0, problem.line, problem.column)
                        });
                        return Settled {
                            typed,
                            effective,
                            problems,
                        };
                    }
                },
            };

        if keys.iter().any(String::is_empty) {
            // The error is not under any known key, so there is nothing to
            // repair key by key. Cannot happen while the defaults fit the type.
            break;
        }

        // Report the keys the person actually wrote; a dependent key that was
        // dragged along silently would read as an accusation.
        for key in &keys {
            if tree::get(user, key).is_none() && keys.len() > 1 {
                continue;
            }
            // A key whose last valid value failed too is rejected a second
            // time, down to the default; the person hears about it once.
            if problems
                .iter()
                .any(|problem| problem.key.as_deref() == Some(key.as_str()))
            {
                continue;
            }
            let (line, column) = locate(user_text, key).unwrap_or((0, 0));
            problems.push(Problem {
                kind: ProblemKind::Value,
                key: Some(key.clone()),
                line,
                column,
                message: format!("{key}: {message}"),
            });
        }

        let again = keys.iter().any(|key| rejected.contains(key));
        for key in keys {
            let source = match last_valid {
                Some(last_valid) if !again => last_valid,
                _ => defaults,
            };
            match tree::get(source, &key)
                .or_else(|| tree::get(defaults, &key))
                .cloned()
            {
                Some(value) => tree::set(&mut effective, &key, value),
                None => tree::remove(&mut effective, &key),
            }
            rejected.push(key);
        }
    }

    // The emergency line of S2.
    problems.push(Problem {
        kind: ProblemKind::Value,
        key: None,
        line: 0,
        column: 0,
        message: format!(
            "{} could not be repaired key by key; built-in defaults are in use",
            T::FILE_NAME
        ),
    });
    let typed = serde_json::from_value(defaults.clone()).unwrap_or_default();
    Settled {
        typed,
        effective: defaults.clone(),
        problems,
    }
}

fn first_broken_rule<T: Document>(typed: &T) -> Option<(Vec<String>, String)> {
    T::rules().iter().find_map(|rule| {
        let message = (rule.check)(typed).err()?;
        Some((
            rule.keys.iter().map(|key| key.to_string()).collect(),
            message,
        ))
    })
}

/// The longest prefix of an error path that names a key of the defaults.
///
/// The type reports `terminal.palette[3]`; what can be given a last valid
/// value is `terminal.palette`.
fn known_prefix(defaults: &Value, path: &serde_path_to_error::Path) -> String {
    let mut node = defaults;
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.iter() {
        let Segment::Map { key } = segment else { break };
        let Some(child) = node.as_object().and_then(|object| object.get(key)) else {
            break;
        };
        parts.push(key);
        node = child;
    }
    parts.join(".")
}

/// Keys the person wrote inside a known section that nothing reads.
///
/// Top-level names are left alone unless they look like a typo: a section this
/// build does not know may belong to a plugin that is not installed or to a
/// newer molf, and S5 promises to keep it without complaint.
fn unknown_keys<T: Document>(user: &Value, user_text: &str) -> Vec<Problem> {
    fn walk(known: &Value, user: &Value, path: &str, text: &str, out: &mut Vec<Problem>) {
        let (Some(known), Some(user)) = (known.as_object(), user.as_object()) else {
            return;
        };
        for (key, value) in user {
            let child_path = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            if let Some(known_child) = known.get(key) {
                walk(known_child, value, &child_path, text, out);
                continue;
            }
            if path.is_empty() && key == "$schema" {
                continue;
            }
            let near = nearest(key, known.keys().map(String::as_str));
            if path.is_empty() && near.is_none() {
                continue;
            }
            let hint = near
                .map(|near| format!(", did you mean `{near}`?"))
                .unwrap_or_default();
            let (line, column) = locate(text, &child_path).unwrap_or((0, 0));
            out.push(Problem {
                kind: ProblemKind::UnknownKey,
                key: Some(child_path.clone()),
                line,
                column,
                message: format!("unknown key `{child_path}`{hint}"),
            });
        }
    }

    let mut out = Vec::new();
    walk(
        &document::all_defaults::<T>(),
        user,
        "",
        user_text,
        &mut out,
    );
    out
}

/// A name close enough to be the one that was meant: a transposition, a
/// dropped or a doubled letter.
pub fn nearest<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    candidates
        .map(|candidate| (strsim::damerau_levenshtein(name, candidate), candidate))
        .filter(|(distance, candidate)| *distance > 0 && *distance <= 2 && candidate.len() > 3)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

/// Line and column of the property `key` in the person's text.
pub(crate) fn locate(text: &str, key: &str) -> Option<(u32, u32)> {
    let parsed =
        jsonc_parser::parse_to_ast(text, &Default::default(), &ParseOptions::default()).ok()?;
    let mut object = match parsed.value? {
        ast::Value::Object(object) => object,
        _ => return None,
    };
    let mut range: Option<Range> = None;
    for part in key.split('.') {
        // The last of duplicate properties is the one that took effect.
        let index = object
            .properties
            .iter()
            .rposition(|property| property.name.as_str() == part)?;
        let property = object.properties.swap_remove(index);
        range = Some(property.range);
        match property.value {
            ast::Value::Object(child) => object = child,
            _ => {
                object = ast::Object {
                    range: property.range,
                    properties: Vec::new(),
                }
            }
        }
    }
    range.map(|range| line_and_column(text, range.start))
}

/// 1-based, columns counted in characters — what an editor shows.
pub fn line_and_column(text: &str, offset: usize) -> (u32, u32) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(1, |last| last.chars().count() + 1);
    (line as u32, column as u32)
}
