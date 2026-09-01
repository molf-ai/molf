//! Settings: layers on disk, one merged tree in memory.
//!
//! Two decisions shape everything here, and both differ from Zed on purpose.
//!
//! **Merging happens on JSON, not on types.** Zed merges a single typed tree of
//! `Option` fields (`settings_content/src/merge_from.rs`), which is precise but
//! closed: a plugin cannot add a field to a Rust struct that was compiled
//! months earlier. Merging values means the host treats its own settings and a
//! plugin's the same way — one code path, one set of rules, and a plugin's
//! section is not a special case.
//!
//! **Typing happens at the edge.** A subsystem asks for its section and gets a
//! typed struct; if a key in it is broken, that key is dropped and reported,
//! and the rest of the section still applies.

pub mod edit;
pub mod schema;
pub mod watch;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// Where a value came from. Later layers win; the order is the whole priority
/// rule, and there is nothing else to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    /// Shipped inside the binary. Never read from disk, so it cannot be broken.
    Default,
    /// The file the user edits.
    User,
    /// `.molf/settings.json` next to a project.
    Project,
}

impl Layer {
    pub fn name(self) -> &'static str {
        match self {
            Layer::Default => "default",
            Layer::User => "user",
            Layer::Project => "project",
        }
    }
}

/// Something wrong with a file, with enough detail to fix it without searching.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub layer: Layer,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}: {}", self.layer.name(), self.line, self.column, self.message)
    }
}

/// The merged tree plus the record of where each value came from.
#[derive(Debug, Default)]
pub struct Settings {
    merged: Value,
    /// Dotted path → the layer that last wrote it. This is what answers "why is
    /// this on?" — the question every settings UI eventually has to answer, and
    /// the reason merging keeps a record instead of just overwriting.
    provenance: BTreeMap<String, Layer>,
    problems: Vec<Problem>,
}

impl Settings {
    /// Read the layers, weakest first.
    pub fn load(layers: &[(Layer, &str)]) -> Self {
        let mut this = Self { merged: Value::Object(Map::new()), ..Default::default() };

        for (layer, text) in layers {
            let parsed = match jsonc_parser::parse_to_serde_value(text, &Default::default()) {
                Ok(Some(value)) => value,
                Ok(None) => continue,
                Err(error) => {
                    // A broken file loses only itself: the layers that parsed
                    // are already merged, and the ones after it still will be.
                    this.problems.push(Problem {
                        layer: *layer,
                        line: error.line_display(),
                        column: error.column_display(),
                        message: error.kind().to_string(),
                    });
                    continue;
                }
            };

            let Value::Object(object) = parsed else {
                this.problems.push(Problem {
                    layer: *layer,
                    line: 1,
                    column: 1,
                    message: "settings are an object".to_string(),
                });
                continue;
            };

            merge(&mut this.merged, Value::Object(object), *layer, "", &mut this.provenance);
        }

        this
    }

    /// Read one subsystem's section.
    ///
    /// A key that does not fit the type is dropped and reported; everything
    /// else in the section still applies. Zed buys the same property with a
    /// macro that wraps every field in a fallible deserializer
    /// (`settings_content/src/fallible_options.rs`); here it falls out of
    /// having the value tree and the error path in the same place.
    pub fn section<T: DeserializeOwned + Default>(&mut self, name: &str) -> T {
        let Some(section) = self.merged.get(name).cloned() else {
            return T::default();
        };
        self.deserialize_dropping_bad_keys(name, section)
    }

    /// A plugin's section, untyped: the host has no type for it, and the schema
    /// that validates it comes from the plugin's own manifest.
    pub fn plugin(&self, id: &str) -> Option<&Value> {
        self.merged.get("plugins")?.get(id)
    }

    /// Which layer decided this value. Path is dotted: `terminal.font_size`.
    pub fn source_of(&self, path: &str) -> Option<Layer> {
        self.provenance.get(path).copied()
    }

    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    pub fn merged(&self) -> &Value {
        &self.merged
    }

    /// How many paths the provenance record holds — the cost of knowing where
    /// every value came from.
    pub fn provenance_len(&self) -> usize {
        self.provenance.len()
    }

    fn deserialize_dropping_bad_keys<T: DeserializeOwned + Default>(
        &mut self,
        name: &str,
        mut section: Value,
    ) -> T {
        // Bounded: one round per broken key, and a section has finitely many.
        for _ in 0..64 {
            let deserializer = section.clone();
            match serde_path_to_error::deserialize::<_, T>(deserializer) {
                Ok(value) => return value,
                Err(error) => {
                    let path = error.path().to_string();
                    let message = format!("{name}.{path}: {}", error.inner());
                    let layer = self
                        .provenance
                        .get(&format!("{name}.{path}"))
                        .copied()
                        .unwrap_or(Layer::User);
                    self.problems.push(Problem { layer, line: 0, column: 0, message });

                    // Drop the offending key and try again: the rest of the
                    // section is still good, and a typo in one line should not
                    // reset a subsystem to its defaults.
                    if !remove_path(&mut section, &path) {
                        return T::default();
                    }
                }
            }
        }
        T::default()
    }
}

/// Objects merge key by key; everything else replaces.
///
/// Arrays replace rather than concatenate, and that is a decision, not an
/// omission: a user who lists three items means those three, not "the
/// defaults plus three".
fn merge(
    into: &mut Value,
    from: Value,
    layer: Layer,
    path: &str,
    provenance: &mut BTreeMap<String, Layer>,
) {
    match (into, from) {
        (Value::Object(target), Value::Object(source)) => {
            for (key, value) in source {
                let child_path =
                    if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                match target.get_mut(&key) {
                    Some(existing) => merge(existing, value, layer, &child_path, provenance),
                    None => {
                        mark(&value, layer, &child_path, provenance);
                        target.insert(key, value);
                    }
                }
            }
        }
        (target, source) => {
            mark(&source, layer, path, provenance);
            *target = source;
        }
    }
}

fn mark(value: &Value, layer: Layer, path: &str, provenance: &mut BTreeMap<String, Layer>) {
    provenance.insert(path.to_string(), layer);
    if let Value::Object(object) = value {
        for (key, child) in object {
            mark(child, layer, &format!("{path}.{key}"), provenance);
        }
    }
}

/// Remove a value by the dotted path serde reported. Returns false if the path
/// does not lead anywhere — then there is nothing to drop and the section is
/// beyond saving.
fn remove_path(value: &mut Value, path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('.').filter(|part| !part.is_empty()).collect();
    let Some(last) = parts.pop() else { return false };

    let mut current = value;
    for part in parts {
        match current {
            Value::Object(object) => match object.get_mut(part) {
                Some(child) => current = child,
                None => return false,
            },
            _ => return false,
        }
    }

    match current {
        Value::Object(object) => object.shift_remove(last).is_some(),
        _ => false,
    }
}
