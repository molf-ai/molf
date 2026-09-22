//! Changing values in a file a person owns (S8).
//!
//! The requirement is not "write JSON" but "write JSON and give the file back
//! intact": comments where they were, indentation as chosen, key order
//! untouched, keys nobody here knows left alone. A settings screen that
//! reformats the file on every toggle is a settings screen people stop using.
//!
//! Zed does this with a tree-sitter query and byte-range replacement
//! (`crates/settings_json/`, ~700 lines). The crate we already parse with has
//! a CST that does it directly.

use jsonc_parser::cst::{CstInputValue, CstObject, CstRootNode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One change. The path is a list, not a dotted string, so a key that contains
/// a dot can be named exactly. Same shape as `molf_proto::SettingsEdit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case")]
pub enum Edit {
    Set {
        path: Vec<String>,
        value: Value,
    },
    /// Remove the override. The default is never written in its place (S9):
    /// the file says only what the person decided, and tomorrow's better
    /// default is not frozen into it today.
    Reset {
        path: Vec<String>,
    },
}

impl Edit {
    pub fn path(&self) -> &[String] {
        match self {
            Edit::Set { path, .. } | Edit::Reset { path } => path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// The text is not JSONC; there is no tree to edit.
    Syntax {
        line: u32,
        column: u32,
        message: String,
    },
    EmptyPath,
    /// A parent on the path holds something that is not an object. Replacing
    /// it would destroy what the person wrote there, so the edit is refused.
    NotAnObject {
        key: String,
    },
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::Syntax {
                line,
                column,
                message,
            } => write!(f, "{line}:{column}: {message}"),
            EditError::EmptyPath => write!(f, "an edit names a key"),
            EditError::NotAnObject { key } => write!(f, "`{key}` is not an object"),
        }
    }
}

impl std::error::Error for EditError {}

/// Apply the edits in order and return the new text.
pub fn apply(text: &str, edits: &[Edit]) -> Result<String, EditError> {
    let root = parse(text)?;
    for edit in edits {
        match edit {
            Edit::Set { path, value } => set(&root, path, value)?,
            Edit::Reset { path } => reset(&root, path)?,
        }
    }
    Ok(root.to_string())
}

pub fn parse(text: &str) -> Result<CstRootNode, EditError> {
    CstRootNode::parse(text, &Default::default()).map_err(|error| EditError::Syntax {
        line: error.line_display() as u32,
        column: error.column_display() as u32,
        message: error.kind().to_string(),
    })
}

fn set(root: &CstRootNode, path: &[String], value: &Value) -> Result<(), EditError> {
    let (last, parents) = path.split_last().ok_or(EditError::EmptyPath)?;
    // `_or_set` creates the root object in an empty file — which is exactly
    // what should happen the first time a settings screen writes anything.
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

fn reset(root: &CstRootNode, path: &[String]) -> Result<(), EditError> {
    if path.is_empty() {
        return Err(EditError::EmptyPath);
    }
    let Some(mut object) = root.object_value() else {
        return Ok(());
    };
    let mut chain: Vec<CstObject> = Vec::new();
    for part in &path[..path.len() - 1] {
        let Some(child) = object.object_value(part) else {
            return Ok(());
        };
        chain.push(object);
        object = child;
    }
    let Some(property) = object.get(&path[path.len() - 1]) else {
        return Ok(());
    };
    property.remove();

    // A section emptied by the reset goes too — `"terminal": {}` is an
    // override of nothing. One that still holds a comment stays: the comment
    // is the person's, and it may be the only thing they wanted there.
    let mut parts = path[..path.len() - 1].iter().rev();
    while let (Some(parent), Some(part)) = (chain.pop(), parts.next()) {
        if !is_bare(&object) {
            break;
        }
        if let Some(property) = parent.get(part) {
            property.remove();
        }
        object = parent;
    }
    Ok(())
}

/// No properties and no comments: nothing a person would miss.
fn is_bare(object: &CstObject) -> bool {
    object.properties().is_empty() && !object.children().iter().any(|child| child.is_comment())
}

/// The CST takes its own value type rather than `serde_json::Value`, because a
/// number in a file is the text the person typed — `1.50` is not `1.5`.
pub fn to_input(value: &Value) -> CstInputValue {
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

    fn path(dotted: &str) -> Vec<String> {
        dotted.split('.').map(str::to_string).collect()
    }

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
                Edit::Set {
                    path: path("terminal.font_size"),
                    value: json!(18),
                },
                Edit::Set {
                    path: path("terminal.cursor"),
                    value: json!("bar"),
                },
                Edit::Set {
                    path: path("sidebar.side"),
                    value: json!("left"),
                },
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
        assert!(crate::load::parse_layer(&edited).is_ok());
    }

    #[test]
    fn reset_removes_the_override_and_the_section_it_emptied() {
        let text = "{\n  \"terminal\": { \"font_size\": 15 },\n  \"agent\": { \"notify\": \"never\" }\n}\n";
        let edited = apply(
            text,
            &[Edit::Reset {
                path: path("terminal.font_size"),
            }],
        )
        .unwrap();
        assert!(!edited.contains("terminal"), "{edited}");
        assert!(edited.contains("\"notify\": \"never\""), "{edited}");
        assert!(
            !edited.contains("13"),
            "reset never writes the default in: {edited}"
        );
    }

    #[test]
    fn reset_keeps_a_section_that_still_says_something() {
        let edited = apply(
            COMMENTED,
            &[Edit::Reset {
                path: path("terminal.font_size"),
            }],
        )
        .unwrap();
        assert!(edited.contains("future_key"), "{edited}");
        assert!(!edited.contains("font_size"), "{edited}");

        let commented =
            "{\n  \"terminal\": {\n    // tried 15, too big\n    \"font_size\": 14\n  }\n}\n";
        let edited = apply(
            commented,
            &[Edit::Reset {
                path: path("terminal.font_size"),
            }],
        )
        .unwrap();
        assert!(edited.contains("// tried 15, too big"), "{edited}");
    }

    #[test]
    fn reset_of_something_absent_changes_nothing() {
        let edited = apply(
            COMMENTED,
            &[Edit::Reset {
                path: path("terminal.bell"),
            }],
        )
        .unwrap();
        assert_eq!(edited, COMMENTED);
    }

    #[test]
    fn set_refuses_to_replace_a_non_object_parent() {
        let error = apply(
            "{ \"terminal\": 5 }",
            &[Edit::Set {
                path: path("terminal.font_size"),
                value: json!(1),
            }],
        )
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
        let edited = apply(
            "",
            &[Edit::Set {
                path: path("terminal.bell"),
                value: json!(true),
            }],
        )
        .unwrap();
        assert_eq!(
            crate::load::parse_layer(&edited).unwrap(),
            json!({ "terminal": { "bell": true } })
        );
    }

    #[test]
    fn a_broken_file_is_not_edited() {
        let error = apply("{ \"a\": ", &[Edit::Reset { path: path("a") }]).unwrap_err();
        assert!(
            matches!(error, EditError::Syntax { line: 1, .. }),
            "{error:?}"
        );
    }
}
