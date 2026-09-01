//! Rebinding a key from the interface.
//!
//! The model is VSCode's, and it is the only one that keeps the promise made in
//! `vision.md`: **defaults are never edited.** A person who changes a shortcut
//! writes an override into their own file; a person who changes their mind
//! deletes it and the default comes back on its own. Nothing in the shipped
//! layers is ever rewritten, so an upgrade that improves the defaults reaches
//! everyone who did not deliberately opt out of them.
//!
//! The file is edited as a syntax tree rather than re-serialised, because it is
//! a file a person owns: their comments, their key order, their indentation.

use anyhow::{Result, anyhow};
use jsonc_parser::cst::{CstInputValue, CstObject, CstRootNode};

/// Bind `keystrokes` to `command` in the user's keymap, replacing whatever they
/// had bound there before.
///
/// `context` picks the section: `None` is the global one. A section that does
/// not exist yet is appended.
pub fn rebind(text: &str, context: Option<&str>, keystrokes: &str, command: &str) -> Result<String> {
    let root = parse(text)?;
    let bindings = section_bindings(&root, context)?;

    match bindings.get(keystrokes) {
        Some(property) => property.set_value(CstInputValue::String(command.to_string())),
        None => {
            bindings.append(keystrokes, CstInputValue::String(command.to_string()));
        }
    }
    Ok(root.to_string())
}

/// Take the key away from everything weaker — the `"ctrl-x": null` form.
pub fn unbind(text: &str, context: Option<&str>, keystrokes: &str) -> Result<String> {
    let root = parse(text)?;
    let bindings = section_bindings(&root, context)?;

    match bindings.get(keystrokes) {
        Some(property) => property.set_value(CstInputValue::Null),
        None => {
            bindings.append(keystrokes, CstInputValue::Null);
        }
    }
    Ok(root.to_string())
}

/// Drop the user's override for this key, so the shipped default applies again.
///
/// Deleting rather than writing the default back is the point: the user's file
/// says only what the user decided, and tomorrow's better default is not
/// frozen into it today.
pub fn reset(text: &str, context: Option<&str>, keystrokes: &str) -> Result<String> {
    let root = parse(text)?;
    let bindings = section_bindings(&root, context)?;

    if let Some(property) = bindings.get(keystrokes) {
        property.remove();
    }
    Ok(root.to_string())
}

fn parse(text: &str) -> Result<CstRootNode> {
    CstRootNode::parse(text, &Default::default()).map_err(|error| {
        anyhow!("{}:{}: {}", error.line_display(), error.column_display(), error.kind())
    })
}

/// Find the `bindings` object of the section for `context`, creating the
/// section if the user has none for it yet.
fn section_bindings(root: &CstRootNode, context: Option<&str>) -> Result<CstObject> {
    let sections = root.array_value_or_set();

    for element in sections.elements() {
        let Some(section) = element.as_object() else { continue };
        let declared = section
            .get("context")
            .and_then(|property| property.value())
            .and_then(|value| value.as_string_lit())
            .map(|literal| literal.decoded_value())
            .transpose()?;

        if declared.as_deref() == context {
            return Ok(section.object_value_or_set("bindings"));
        }
    }

    let mut fields = Vec::new();
    if let Some(context) = context {
        fields.push(("context".to_string(), CstInputValue::String(context.to_string())));
    }
    fields.push(("bindings".to_string(), CstInputValue::Object(Vec::new())));

    let appended = sections.append(CstInputValue::Object(fields));
    appended
        .as_object()
        .map(|section| section.object_value_or_set("bindings"))
        .ok_or_else(|| anyhow!("could not create a section"))
}
