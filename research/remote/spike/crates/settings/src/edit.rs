//! Changing one value in the file a person owns.
//!
//! The requirement is not "write JSON" but "write JSON and give the file back
//! unrecognisably intact": comments where they were, indentation as chosen,
//! key order untouched. A settings screen that reformats the file on every
//! toggle is a settings screen people stop using.
//!
//! Zed does this with a tree-sitter query and byte-range replacement
//! (`crates/settings_json/`, ~700 lines). The same crate we already parse with
//! has a CST that does it directly.

use anyhow::{Result, anyhow};
use jsonc_parser::cst::{CstInputValue, CstRootNode};
use serde_json::Value;

/// Set a value at a dotted path, creating objects along the way.
pub fn set(text: &str, path: &str, value: Value) -> Result<String> {
    let root = CstRootNode::parse(text, &Default::default())
        .map_err(|error| anyhow!("{}:{}: {}", error.line_display(), error.column_display(), error.kind()))?;
    // `_or_set` creates the object when the file is empty — which is exactly
    // what should happen the first time a settings screen writes anything.
    let mut object = root.object_value_or_set();

    let mut parts = path.split('.').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            match object.get(part) {
                Some(property) => property.set_value(to_input(&value)),
                None => {
                    object.append(part, to_input(&value));
                }
            }
            return Ok(root.to_string());
        }
        object = object.object_value_or_set(part);
    }

    Err(anyhow!("empty path"))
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
            object.iter().map(|(key, value)| (key.clone(), to_input(value))).collect(),
        ),
    }
}
