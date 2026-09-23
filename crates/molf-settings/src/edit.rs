//! Changing values in a file a person owns (S8).
//!
//! The requirement is not "write JSON" but "write JSON and give the file back
//! intact": comments where they were, indentation as chosen, key order
//! untouched, keys nobody here knows left alone. A menu that reformats the
//! file on every click is a menu people stop using.
//!
//! The one writer is the window's theme and mode menu (C12), so an edit is
//! only ever "set this key".
//!
//! Zed does this with a tree-sitter query and byte-range replacement
//! (`crates/settings_json/`, ~700 lines). The crate we already parse with has
//! a CST that does it directly.

use jsonc_parser::cst::{CstInputValue, CstRootNode};
use serde::Serialize;
use serde_json::Value;

use crate::problem::Place;

/// Set one key. The path is a list, not a dotted string, so a key that
/// contains a dot can be named exactly.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    path: Vec<String>,
    value: Value,
}

impl Edit {
    /// `value` is the typed value — `Mode::Dark`, not `"dark"` — so what is
    /// written is spelled the way the loader reads it.
    pub fn set(path: &[&str], value: impl Serialize) -> Edit {
        assert!(!path.is_empty(), "an edit names a key");
        Edit {
            path: path.iter().map(|part| part.to_string()).collect(),
            value: serde_json::to_value(value).expect("a settings value is plain JSON"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EditError {
    /// The text is not JSONC; there is no tree to edit.
    Syntax { place: Place, detail: String },
    /// A parent on the path holds something that is not an object. Replacing
    /// it would destroy what the person wrote there, so the edit is refused.
    NotAnObject { key: String },
}

/// Apply the edits in order and return the new text.
pub(crate) fn apply(text: &str, edits: &[Edit]) -> Result<String, EditError> {
    let root = CstRootNode::parse(text, &Default::default()).map_err(|error| EditError::Syntax {
        place: Place {
            line: error.line_display() as u32,
            column: error.column_display() as u32,
        },
        detail: error.kind().to_string(),
    })?;
    for edit in edits {
        set(&root, &edit.path, &edit.value)?;
    }
    Ok(root.to_string())
}

fn set(root: &CstRootNode, path: &[String], value: &Value) -> Result<(), EditError> {
    let (last, parents) = path
        .split_last()
        .expect("`Edit::set` refuses an empty path");
    // `_or_set` creates the root object in an empty file — which is exactly
    // what should happen the first time the menu writes anything.
    let mut object = root.object_value_or_set();
    for (depth, part) in parents.iter().enumerate() {
        object = object
            .object_value_or_create(part)
            .ok_or_else(|| EditError::NotAnObject {
                key: path[..=depth].join("."),
            })?;
    }
    match object.get(last) {
        Some(property) => property.set_value(to_input(value)),
        None => {
            object.append(last, to_input(value));
        }
    }
    Ok(())
}

/// The CST takes its own value type rather than `serde_json::Value`, because a
/// number in a file is the text the person typed — `1.50` is not `1.5`.
fn to_input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(value) => CstInputValue::Bool(*value),
        Value::Number(number) => CstInputValue::Number(number.to_string()),
        Value::String(text) => CstInputValue::String(text.clone()),
        Value::Array(items) => CstInputValue::Array(items.iter().map(to_input).collect()),
        Value::Object(object) => CstInputValue::Object(
            object
                .iter()
                .map(|(key, value)| (key.clone(), to_input(value)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const COMMENTED: &str = r#"// my settings
{
    // I like it big
    "terminal": {
        "font_size": 15, // trailing note
        "future_key": [1, 2]
    },
    "plugin.thing": { "kept": true }
}
"#;

    #[test]
    fn set_keeps_comments_order_indentation_and_unknown_keys() {
        let edited = apply(
            COMMENTED,
            &[
                Edit::set(&["terminal", "font_size"], 18),
                Edit::set(&["terminal", "cursor"], "bar"),
                Edit::set(&["sidebar", "side"], "left"),
            ],
        )
        .unwrap();

        assert!(
            edited.starts_with("// my settings\n{\n    // I like it big\n"),
            "{edited}"
        );
        assert!(
            edited.contains("\"font_size\": 18, // trailing note"),
            "{edited}"
        );
        assert!(edited.contains("\"future_key\": [1, 2]"), "{edited}");
        assert!(
            edited.contains("\"plugin.thing\": { \"kept\": true }"),
            "{edited}"
        );
        assert!(
            edited.contains("\n        \"cursor\": \"bar\""),
            "four-space indentation: {edited}"
        );
        let cursor = edited.find("cursor").unwrap();
        assert!(
            edited.find("future_key").unwrap() < cursor,
            "new keys go last: {edited}"
        );
        assert!(crate::load::parse_layer("settings.json", &edited).is_ok());
    }

    #[test]
    fn set_refuses_to_replace_a_non_object_parent() {
        let error = apply("{ \"terminal\": 5 }", &[Edit::set(&["terminal", "font_size"], 1)])
            .unwrap_err();
        assert_eq!(
            error,
            EditError::NotAnObject {
                key: "terminal".to_string()
            }
        );
    }

    #[test]
    fn set_writes_into_an_empty_file() {
        let edited = apply("", &[Edit::set(&["terminal", "bell"], true)]).unwrap();
        assert_eq!(
            crate::load::parse_layer("settings.json", &edited).unwrap(),
            json!({ "terminal": { "bell": true } })
        );
    }

    #[test]
    fn a_broken_file_is_not_edited() {
        let error = apply("{ \"a\": ", &[Edit::set(&["a"], 1)]).unwrap_err();
        assert!(
            matches!(error, EditError::Syntax { place: Place { line: 1, .. }, .. }),
            "{error:?}"
        );
    }
}
