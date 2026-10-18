//! Changing `keymap.json` from the settings window (C13): give a command new
//! keys, or give it its shipped ones back. The file stays the person's —
//! comments, order and every row this does not concern are kept — because
//! the edit goes through the syntax tree, as `settings.json`'s do (C12).
//!
//! What is written is the smallest set of rows that makes the layers say
//! what the person asked for, in the person's layer only:
//!
//! * new keys for a command: a row `"key": command` in a section of the
//!   command's context, `null` for each shipped key of the command so the
//!   old one stops working, and the person's earlier rows for the command
//!   gone. A key another command had simply changes hands: the person's
//!   layer is stronger than the shipped ones (K2).
//! * back to the shipped keys: the person's rows for the command gone, and
//!   the `null`s over its shipped keys with them.
//!
//! Nothing here knows GPUI: the effective keys are worked out from the
//! loaded layers the same way GPUI resolves them — per key and context, the
//! last row wins.

use jsonc_parser::cst::{CstInputValue, CstObject, CstRootNode};
use serde_json::Value;

use crate::{
    context,
    load::{Binding, Loaded, Source},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// The file is not JSONC right now: somebody is typing in it.
    Syntax(String),
    /// The file's root, `bindings` or a section is not what the format
    /// says; replacing it would lose what the person wrote there.
    NotAKeymap,
}

/// A command as the keymap names it: its id, the arguments it is run with,
/// and the context its keys live in.
#[derive(Debug, Clone, PartialEq)]
pub struct Target<'a> {
    pub command: &'a str,
    pub args: Option<&'a Value>,
    pub context: Option<&'a str>,
}

impl Target<'_> {
    fn is(&self, binding: &Binding) -> bool {
        binding.command.as_deref() == Some(self.command) && binding.args.as_ref() == self.args
    }

    fn value(&self) -> Value {
        match self.args {
            None => Value::String(self.command.to_string()),
            Some(args) => Value::Array(vec![Value::String(self.command.to_string()), args.clone()]),
        }
    }
}

fn same_context(a: Option<&str>, b: Option<&str>) -> bool {
    a.map(context::normalise) == b.map(context::normalise)
}

/// What each key in `context` does now, the last row winning: pairs of the
/// canonical key and the binding that has it (`command: None` for a key
/// taken away).
fn effective<'a>(loaded: &'a Loaded, wanted: Option<&str>) -> Vec<(&'a str, &'a Binding)> {
    let mut out: Vec<(&str, &Binding)> = Vec::new();
    for binding in &loaded.bindings {
        if !same_context(binding.context.as_deref(), wanted) {
            continue;
        }
        match out.iter_mut().find(|(key, _)| *key == binding.keystrokes) {
            Some(slot) => slot.1 = binding,
            None => out.push((binding.keystrokes.as_str(), binding)),
        }
    }
    out
}

/// The keys that run `target` now, as written — the way GPUI is given them.
pub fn keys(loaded: &Loaded, target: &Target) -> Vec<String> {
    effective(loaded, target.context)
        .into_iter()
        .filter(|(_, binding)| target.is(binding))
        .map(|(_, binding)| binding.written.clone())
        .collect()
}

/// The command `keystrokes` (canonical) runs in `context` now, if any.
pub fn owner<'a>(loaded: &'a Loaded, keystrokes: &str, context: Option<&str>) -> Option<&'a Binding> {
    effective(loaded, context)
        .into_iter()
        .find(|(key, binding)| *key == keystrokes && binding.command.is_some())
        .map(|(_, binding)| binding)
}

/// Whether the person's file changes anything about `target`: a row of
/// theirs names it, or takes one of its shipped keys away.
pub fn changed(loaded: &Loaded, target: &Target) -> bool {
    let shipped = shipped_keys(loaded, target);
    loaded
        .bindings
        .iter()
        .filter(|b| b.source == Source::User && same_context(b.context.as_deref(), target.context))
        .any(|binding| target.is(binding) || (binding.command.is_none() && shipped.contains(&binding.keystrokes)))
}

/// The canonical keys the shipped layers give `target`.
fn shipped_keys(loaded: &Loaded, target: &Target) -> Vec<String> {
    let shipped = Loaded {
        platform: loaded.platform,
        bindings: loaded.bindings.iter().filter(|b| b.source != Source::User).cloned().collect(),
        problems: Vec::new(),
    };
    effective(&shipped, target.context)
        .into_iter()
        .filter(|(_, binding)| target.is(binding))
        .map(|(key, _)| key.to_string())
        .collect()
}

/// `text` — the person's file, `None` when there is none — with `target`
/// on `key` (as written) and nothing else.
pub fn rebind(text: Option<&str>, loaded: &Loaded, target: &Target, key: &str) -> Result<String, EditError> {
    let canonical =
        crate::keystroke::canonical(key, loaded.platform).map_err(|error| EditError::Syntax(format!("{error:?}")))?;
    let shipped = shipped_keys(loaded, target);
    edit(text, target.context, |section| {
        remove_rows(section, loaded, target, &shipped);
        for old in shipped.iter().filter(|old| **old != canonical) {
            set(section, old, Value::Null);
        }
        set(section, key, target.value());
    })
}

/// `text` with `target` back on its shipped keys.
pub fn reset(text: Option<&str>, loaded: &Loaded, target: &Target) -> Result<String, EditError> {
    let shipped = shipped_keys(loaded, target);
    edit(text, target.context, |section| remove_rows(section, loaded, target, &shipped))
}

/// Takes out the person's rows about `target` in this section: those that
/// bind it, and the `null`s over its shipped keys.
fn remove_rows(section: &CstObject, loaded: &Loaded, target: &Target, shipped: &[String]) {
    for property in section.properties() {
        let Some(name) = property.decoded_name() else { continue };
        let Ok(canonical) = crate::keystroke::canonical(&name, loaded.platform) else { continue };
        let value = property.value().and_then(|value| value.to_serde_value());
        let binds_target = match &value {
            Some(Value::String(command)) => target.args.is_none() && command == target.command,
            Some(Value::Array(parts)) => {
                parts.first().and_then(Value::as_str) == Some(target.command) && parts.get(1) == target.args
            }
            _ => false,
        };
        let frees_shipped = matches!(value, Some(Value::Null)) && shipped.contains(&canonical);
        if binds_target || frees_shipped {
            property.remove();
        }
    }
}

fn set(section: &CstObject, key: &str, value: Value) {
    let input = to_input(&value);
    match section.get(key) {
        Some(property) => property.set_value(input),
        None => {
            section.append(key, input);
        }
    }
}

/// The text `keymap.json` starts from when molf creates it.
pub const NEW_FILE: &str = "{\n  \"$schema\": \"./schemas/keymap.json\",\n  \"bindings\": []\n}\n";

/// Runs `change` on the `bindings` object of the person's last section for
/// `context`, made if there is none, and gives the text back.
fn edit(text: Option<&str>, context: Option<&str>, change: impl FnOnce(&CstObject)) -> Result<String, EditError> {
    let source = text.unwrap_or(NEW_FILE);
    let root = CstRootNode::parse(source, &Default::default()).map_err(|error| EditError::Syntax(error.to_string()))?;
    let object = match root.value() {
        None => root.object_value_or_set(),
        Some(_) => root.object_value().ok_or(EditError::NotAKeymap)?,
    };
    let sections = match object.get("bindings") {
        None => object.array_value_or_set("bindings"),
        Some(_) => object.array_value("bindings").ok_or(EditError::NotAKeymap)?,
    };
    let mine = sections.elements().into_iter().rev().filter_map(|element| element.as_object()).find(|section| {
        let written = section.get("context").and_then(|p| p.value()).and_then(|v| v.to_serde_value());
        match (written, context) {
            (None, None) => true,
            (Some(Value::String(written)), Some(wanted)) => same_context(Some(&written), Some(wanted)),
            _ => false,
        }
    });
    let section = match mine {
        Some(section) => section,
        None => {
            let mut fields = Vec::new();
            if let Some(context) = context {
                fields.push(("context".to_string(), CstInputValue::String(context.to_string())));
            }
            fields.push(("bindings".to_string(), CstInputValue::Object(Vec::new())));
            sections.append(CstInputValue::Object(fields)).as_object().ok_or(EditError::NotAKeymap)?
        }
    };
    let bindings = match section.get("bindings") {
        None => section.object_value_or_set("bindings"),
        Some(_) => section.object_value("bindings").ok_or(EditError::NotAKeymap)?,
    };
    change(&bindings);
    Ok(root.to_string())
}

fn to_input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(value) => CstInputValue::Bool(*value),
        Value::Number(number) => CstInputValue::Number(number.to_string()),
        Value::String(text) => CstInputValue::String(text.clone()),
        Value::Array(items) => CstInputValue::Array(items.iter().map(to_input).collect()),
        Value::Object(object) => {
            CstInputValue::Object(object.iter().map(|(key, value)| (key.clone(), to_input(value))).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use molf_platform::Platform;
    use serde_json::json;

    use super::*;
    use crate::load::load;

    const SPLIT_RIGHT: Target = Target { command: "workspace::SplitRight", args: None, context: None };
    const SPLIT_DOWN: Target = Target { command: "workspace::SplitDown", args: None, context: None };

    fn after(text: &str) -> Loaded {
        load(Platform::Linux, Some(text))
    }

    #[test]
    fn a_new_key_replaces_the_shipped_one_and_takes_it_from_its_owner() {
        let before = load(Platform::Linux, None);
        assert_eq!(keys(&before, &SPLIT_RIGHT), ["ctrl-shift-d"]);
        let text = rebind(None, &before, &SPLIT_RIGHT, "ctrl-shift-e").unwrap();
        let now = after(&text);
        assert!(now.problems.is_empty(), "{:?}", now.problems);
        assert_eq!(keys(&now, &SPLIT_RIGHT), ["ctrl-shift-e"]);
        assert!(keys(&now, &SPLIT_DOWN).is_empty(), "the key changed hands");
        assert!(changed(&now, &SPLIT_RIGHT));
        assert!(!changed(&now, &SPLIT_DOWN), "a key taken is not a row about Split down");

        let back = reset(Some(&text), &now, &SPLIT_RIGHT).unwrap();
        let now = after(&back);
        assert_eq!(keys(&now, &SPLIT_RIGHT), ["ctrl-shift-d"]);
        assert_eq!(keys(&now, &SPLIT_DOWN), ["ctrl-shift-e"]);
        assert!(!changed(&now, &SPLIT_RIGHT));
    }

    #[test]
    fn the_persons_file_keeps_its_comments_and_other_rows() {
        let text = "// mine\n{\n  \"bindings\": [\n    // quick\n    { \"bindings\": { \"ctrl-shift-x\": \"workspace::Quit\" } }\n  ]\n}\n";
        let before = after(text);
        let edited = rebind(Some(text), &before, &SPLIT_RIGHT, "ctrl-shift-y").unwrap();
        assert!(edited.starts_with("// mine\n{\n  \"bindings\": [\n    // quick\n"), "{edited}");
        assert!(edited.contains("\"ctrl-shift-x\": \"workspace::Quit\""), "{edited}");
        let now = after(&edited);
        assert_eq!(keys(&now, &SPLIT_RIGHT), ["ctrl-shift-y"]);
        assert_eq!(keys(&now, &Target { command: "workspace::Quit", args: None, context: None }).len(), 2);
    }

    #[test]
    fn a_command_of_a_context_is_bound_in_that_context() {
        let dictate = Target { command: "voice::Dictate", args: None, context: Some("Terminal") };
        let before = load(Platform::Linux, None);
        assert_eq!(keys(&before, &dictate), ["ctrl-q"]);
        let text = rebind(None, &before, &dictate, "ctrl-alt-d").unwrap();
        let now = after(&text);
        assert_eq!(keys(&now, &dictate), ["ctrl-alt-d"]);
        let file: Value =
            jsonc_parser::parse_to_serde_value::<Option<Value>>(&text, &Default::default()).unwrap().unwrap();
        assert_eq!(file["bindings"][0]["context"], json!("Terminal"));
        assert_eq!(
            owner(&now, "ctrl-alt-d", Some("Terminal")).and_then(|b| b.command.as_deref()),
            Some("voice::Dictate")
        );
    }

    #[test]
    fn arguments_tell_commands_apart() {
        let left = json!({ "dir": "left" });
        let focus_left = Target { command: "workspace::FocusPane", args: Some(&left), context: None };
        let before = load(Platform::Linux, None);
        assert_eq!(keys(&before, &focus_left), ["ctrl-shift-left"]);
        let text = rebind(None, &before, &focus_left, "alt-h").unwrap();
        let now = after(&text);
        assert_eq!(keys(&now, &focus_left), ["alt-h"]);
        let right = json!({ "dir": "right" });
        let focus_right = Target { command: "workspace::FocusPane", args: Some(&right), context: None };
        assert_eq!(keys(&now, &focus_right), ["ctrl-shift-right"], "its sibling keeps its key");
    }

    #[test]
    fn a_broken_file_is_not_edited() {
        let before = load(Platform::Linux, None);
        assert!(matches!(
            rebind(Some("{ \"bindings\": ["), &before, &SPLIT_RIGHT, "ctrl-y"),
            Err(EditError::Syntax(_))
        ));
        assert_eq!(rebind(Some("[]"), &before, &SPLIT_RIGHT, "ctrl-y"), Err(EditError::NotAKeymap));
    }
}
