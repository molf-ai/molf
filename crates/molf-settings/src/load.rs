//! From two layers of text to one validated configuration (S3–S5, S7).
//!
//! Merging happens on JSON values, typing happens after the merge. That order
//! is what lets one bad key lose only itself: the merged tree can be repaired
//! key by key until the type accepts it, and every repair is a problem with a
//! place in the person's file.

use jsonc_parser::{ParseOptions, ast};
use serde_json::{Map, Value};
use serde_path_to_error::Segment;

use molf_platform::Platform;

use crate::{
    Document, document,
    file::Revision,
    problem::{Place, Problem, ProblemKind, nearest},
    tree,
};

/// Which layer a value came from (S4). There is no project layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Default,
    User,
}

/// What a client of the settings sees (PR17): values, where they came from,
/// what is wrong, and the revision an edit has to name.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Names the content of the file this was read from.
    pub revision: Revision,
    /// Effective values: the defaults with the valid part of the file on top.
    pub values: Value,
    /// Dotted keys the person's file sets. Everything else is a default.
    pub overridden: Vec<String>,
    pub problems: Vec<Problem>,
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

/// The two trees a file is read against, parsed once per store rather than
/// once per read.
pub(crate) struct Defaults {
    /// What applies on this platform.
    pub applied: Value,
    /// Every key of every platform: a key of the other platform in a file
    /// shared by two machines is not a typo.
    pub known: Value,
}

impl Defaults {
    pub fn of<T: Document>(platform: Platform) -> Defaults {
        Defaults {
            applied: document::defaults::<T>(platform),
            known: document::all_defaults::<T>(),
        }
    }
}

/// The user layer as a tree. An empty file is an empty layer, not an error: it
/// is what a person gets from `touch settings.json`.
pub(crate) fn parse_layer(file: &'static str, text: &str) -> Result<Value, Problem> {
    match jsonc_parser::parse_to_serde_value::<Option<Value>>(text, &ParseOptions::default()) {
        Ok(None) => Ok(Value::Object(Map::new())),
        Ok(Some(value)) if value.is_object() => Ok(value),
        Ok(Some(_)) => Err(Problem {
            file,
            place: Some(Place { line: 1, column: 1 }),
            kind: ProblemKind::NotAnObject,
        }),
        Err(error) => Err(Problem {
            file,
            place: Some(Place {
                line: error.line_display() as u32,
                column: error.column_display() as u32,
            }),
            kind: ProblemKind::Syntax {
                detail: error.kind().to_string(),
            },
        }),
    }
}

pub(crate) struct Settled<T> {
    pub typed: T,
    pub effective: Value,
    pub problems: Vec<Problem>,
}

/// Merge `user` over the defaults and repair the result until `T` accepts it.
///
/// A rejected key takes its value from `last_valid` — the effective tree of
/// the previous successful load — and on the first load from the defaults
/// (S5). It is never reset to a section-wide default, and the keys around it
/// still apply.
pub(crate) fn settle<T: Document>(
    defaults: &Defaults,
    user: &Value,
    user_text: &str,
    last_valid: Option<&Value>,
) -> Settled<T> {
    let defaults_tree = &defaults.applied;
    let mut effective = defaults_tree.clone();
    tree::merge(&mut effective, user);

    // Parsed once for every place this load reports.
    let parsed =
        jsonc_parser::parse_to_ast(user_text, &Default::default(), &ParseOptions::default()).ok();
    let root = parsed.as_ref().and_then(|parsed| parsed.value.as_ref());
    let place = |key: &str| locate(root, user_text, key);

    let mut problems = unknown_keys(T::FILE_NAME, &defaults.known, user, &place);
    let mut rejected: Vec<String> = Vec::new();

    // Each round rejects a key, and a key rejected twice goes to the built-in
    // default, which is valid by test; so the loop ends. The bound is for the
    // case this reasoning missed.
    for _ in 0..256 {
        let error = match serde_path_to_error::deserialize::<_, T>(&effective) {
            Ok(typed) => {
                // In the order of the file, which is the order a person fixes
                // them in; problems without a place last.
                problems.sort_by_key(|problem| (problem.place.is_none(), problem.place));
                return Settled {
                    typed,
                    effective,
                    problems,
                };
            }
            Err(error) => error,
        };

        let key = known_prefix(defaults_tree, error.path());
        if key.is_empty() {
            // The error is not under any known key, so there is nothing to
            // repair key by key. Cannot happen while the defaults fit the type.
            break;
        }

        // A key whose last valid value failed too is rejected a second time,
        // down to the default; the person hears about it once.
        let reported = problems.iter().any(
            |problem| matches!(&problem.kind, ProblemKind::BadValue { key: known, .. } if *known == key),
        );
        if !reported {
            problems.push(Problem {
                file: T::FILE_NAME,
                place: place(&key),
                kind: ProblemKind::BadValue {
                    key: key.clone(),
                    detail: error.inner().to_string(),
                },
            });
        }

        let source = match last_valid {
            Some(last_valid) if !rejected.contains(&key) => last_valid,
            _ => defaults_tree,
        };
        match tree::get(source, &key)
            .or_else(|| tree::get(defaults_tree, &key))
            .cloned()
        {
            Some(value) => tree::set(&mut effective, &key, value),
            None => tree::remove(&mut effective, &key),
        }
        rejected.push(key);
    }

    // The emergency line of S2.
    problems.push(Problem {
        file: T::FILE_NAME,
        place: None,
        kind: ProblemKind::Unrepairable,
    });
    let typed = T::deserialize(defaults_tree)
        .expect("the embedded defaults fit the type; a test loads them on every platform");
    Settled {
        typed,
        effective: defaults_tree.clone(),
        problems,
    }
}

/// The longest prefix of an error path that names a key of the defaults.
///
/// The type reports `terminal.palette[3]`; what can be given a last valid
/// value is `terminal.palette` — and a palette is rejected whole.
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
fn unknown_keys(
    file: &'static str,
    known: &Value,
    user: &Value,
    place: &dyn Fn(&str) -> Option<Place>,
) -> Vec<Problem> {
    fn walk(
        file: &'static str,
        known: &Value,
        user: &Value,
        path: &str,
        place: &dyn Fn(&str) -> Option<Place>,
        out: &mut Vec<Problem>,
    ) {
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
                walk(file, known_child, value, &child_path, place, out);
                continue;
            }
            if path.is_empty() && key == "$schema" {
                continue;
            }
            let near = nearest(key, known.keys().map(String::as_str));
            if path.is_empty() && near.is_none() {
                continue;
            }
            out.push(Problem {
                file,
                place: place(&child_path),
                kind: ProblemKind::UnknownKey {
                    key: child_path,
                    near: near.map(str::to_string),
                },
            });
        }
    }

    let mut out = Vec::new();
    walk(file, known, user, "", place, &mut out);
    out
}

/// The place of the property `key` in the person's text.
fn locate(root: Option<&ast::Value<'_>>, text: &str, key: &str) -> Option<Place> {
    let mut node = root?;
    let mut start = None;
    for part in key.split('.') {
        let ast::Value::Object(object) = node else {
            return None;
        };
        // The last of duplicate properties is the one that took effect.
        let property = object
            .properties
            .iter()
            .rev()
            .find(|property| property.name.as_str() == part)?;
        start = Some(property.range.start);
        node = &property.value;
    }
    start.map(|offset| Place::at(text, offset))
}
