//! Rebinding a key from the interface (K13).
//!
//! The model is VSCode's, and it is the only one that keeps the promise made
//! in `vision.md`: **defaults are never edited.** A person who changes a
//! shortcut writes an override into their own file; a person who changes their
//! mind deletes it and the default comes back on its own. Nothing in the
//! shipped layers is ever rewritten, so an upgrade that improves the defaults
//! reaches everyone who did not deliberately opt out of them.
//!
//! The file is edited as a syntax tree rather than re-serialised, because it
//! is a file a person owns: their comments, their key order, their indentation.
//!
//! One rule is this module's own: **an edit never destroys another command's
//! row.** Giving `ctrl-shift-x` to a second command while the file already
//! gives it to a first does not replace the first — it adds a row, the loader
//! reports the two as a conflict, and the person decides which one goes. The
//! alternative, replacing silently, is how a shortcut disappears without
//! anyone having removed it.

use jsonc_parser::cst::{CstArray, CstInputValue, CstNode, CstObject, CstObjectProp, CstRootNode};
use molf_settings::{Platform, edit::to_input};
use serde_json::{Value, json};

use crate::{
    context, keystroke,
    load::{Binding, Source, Status},
};

/// One change to the person's keymap.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Give the key to `command` in `context` (`None` is everywhere).
    Bind {
        context: Option<String>,
        keystrokes: String,
        command: String,
        args: Option<Value>,
    },
    /// Write `"key": null`: take the key away from everything weaker.
    Unbind {
        context: Option<String>,
        keystrokes: String,
    },
    /// Remove exactly this invocation (or null), preserving other arguments
    /// of the same command that conflict on the same key.
    ResetValue {
        context: Option<String>,
        keystrokes: String,
        command: Option<String>,
        args: Option<Value>,
    },
    /// Remove the person's rows for this key — only those of `command`, if one
    /// is named — so that whatever ships applies again. Never writes a default
    /// into the file: the file says only what the person decided.
    Reset {
        context: Option<String>,
        keystrokes: String,
        command: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// The text is not JSONC; there is no tree to edit.
    Syntax {
        line: u32,
        column: u32,
        message: String,
    },
    /// The file is JSONC but not shaped like a keymap where the edit has to go.
    Shape(String),
    BadKeystroke(String),
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::Syntax {
                line,
                column,
                message,
            } => write!(f, "{line}:{column}: {message}"),
            EditError::Shape(message) | EditError::BadKeystroke(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for EditError {}

/// The text a keymap file starts from when the interface creates it.
pub const NEW_FILE: &str = "{\n  \"$schema\": \"./schemas/keymap.json\",\n  \"bindings\": []\n}\n";

/// The changes that move a command to a new key — what "rebind" means in the
/// keymap window, where a person clicks the key of one row and presses another.
///
/// `replacing` is the row that was clicked, if the command had a key there. A
/// row of the person's is removed; a shipped one cannot be, so its key is
/// unbound instead, which is what VSCode writes as `-command`. Without either
/// the command would simply have two keys.
pub fn rebind_changes(
    replacing: Option<&Binding>,
    context: Option<&str>,
    keystrokes: &str,
    command: &str,
    args: Option<&Value>,
) -> Vec<Change> {
    let mut changes = Vec::new();
    if let Some(old) = replacing.filter(|old| old.status == Status::Active || old.source == Source::User) {
        changes.push(match old.source {
            Source::User => Change::ResetValue {
                context: old.context.clone(),
                keystrokes: old.written.clone(),
                command: old.command.clone(),
                args: old.args.clone(),
            },
            _ => Change::Unbind {
                context: old.context.clone(),
                keystrokes: old.written.clone(),
            },
        });
    }
    changes.push(Change::Bind {
        context: context.map(str::to_string),
        keystrokes: keystrokes.to_string(),
        command: command.to_string(),
        args: args.cloned(),
    });
    changes
}

/// `rebind_changes` applied to a text.
pub fn rebind(
    text: &str,
    platform: Platform,
    replacing: Option<&Binding>,
    context: Option<&str>,
    keystrokes: &str,
    command: &str,
    args: Option<&Value>,
) -> Result<String, EditError> {
    apply(
        text,
        platform,
        &rebind_changes(replacing, context, keystrokes, command, args),
    )
}

pub fn unbind(
    text: &str,
    platform: Platform,
    context: Option<&str>,
    keystrokes: &str,
) -> Result<String, EditError> {
    let change = Change::Unbind {
        context: context.map(str::to_string),
        keystrokes: keystrokes.to_string(),
    };
    apply(text, platform, &[change])
}

pub fn reset(
    text: &str,
    platform: Platform,
    context: Option<&str>,
    keystrokes: &str,
    command: Option<&str>,
) -> Result<String, EditError> {
    let change = Change::Reset {
        context: context.map(str::to_string),
        keystrokes: keystrokes.to_string(),
        command: command.map(str::to_string),
    };
    apply(text, platform, &[change])
}

/// Apply the changes in order and return the new text. `platform` decides
/// what `secondary` means when rows are compared.
pub fn apply(text: &str, platform: Platform, changes: &[Change]) -> Result<String, EditError> {
    let root =
        CstRootNode::parse(text, &Default::default()).map_err(|error| EditError::Syntax {
            line: error.line_display() as u32,
            column: error.column_display() as u32,
            message: error.kind().to_string(),
        })?;
    let sections = root
        .object_value_or_create()
        .ok_or_else(|| EditError::Shape("a keymap is an object".to_string()))?
        .array_value_or_create("bindings")
        .ok_or_else(|| EditError::Shape("`bindings` is an array of sections".to_string()))?;
    let editor = Editor { sections, platform };

    for change in changes {
        match change {
            Change::Bind {
                context,
                keystrokes,
                command,
                args,
            } => {
                let value = match args {
                    Some(args) => json!([command, args]),
                    None => json!(command),
                };
                editor.bind(context.as_deref(), keystrokes, &value)?;
            }
            Change::Unbind {
                context,
                keystrokes,
            } => editor.unbind(context.as_deref(), keystrokes)?,
            Change::ResetValue { context, keystrokes, command, args } => {
                editor.reset_value(context.as_deref(), keystrokes, command.as_deref(), args.as_ref())?;
            }
            Change::Reset {
                context,
                keystrokes,
                command,
            } => editor.reset(context.as_deref(), keystrokes, command.as_deref())?,
        }
    }
    Ok(root.to_string())
}

struct Editor {
    sections: CstArray,
    platform: Platform,
}

struct Row {
    property: CstObjectProp,
    value: Value,
}

impl Editor {
    fn canonical(&self, keystrokes: &str) -> Result<String, EditError> {
        keystroke::canonical(keystrokes, self.platform)
            .map_err(|error| EditError::BadKeystroke(format!("`{keystrokes}`: {error}")))
    }

    /// The `bindings` objects of every section for this context.
    fn tables(&self, context: Option<&str>) -> Vec<CstObject> {
        let wanted = context.map(context::normalise);
        self.sections
            .elements()
            .iter()
            .filter_map(CstNode::as_object)
            .filter(|section| {
                let declared = section
                    .get("context")
                    .and_then(|property| property.value())
                    .and_then(|value| value.as_string_lit())
                    .and_then(|literal| literal.decoded_value().ok())
                    .map(|declared| context::normalise(&declared));
                declared == wanted
            })
            .filter_map(|section| section.object_value("bindings"))
            .collect()
    }

    /// The person's rows for this key in this context, however they spelt it.
    fn rows(&self, context: Option<&str>, canonical: &str) -> Vec<Row> {
        let mut rows = Vec::new();
        for table in self.tables(context) {
            for property in table.properties() {
                let spelt = property.name().and_then(|name| name.decoded_value().ok());
                let same = spelt
                    .and_then(|spelt| keystroke::canonical(&spelt, self.platform).ok())
                    .is_some_and(|spelt| spelt == canonical);
                if same {
                    let value = property
                        .value()
                        .and_then(|value| value.to_serde_value())
                        .unwrap_or(Value::Null);
                    rows.push(Row { property, value });
                }
            }
        }
        rows
    }

    fn bind(
        &self,
        context: Option<&str>,
        keystrokes: &str,
        value: &Value,
    ) -> Result<(), EditError> {
        let rows = self.rows(context, &self.canonical(keystrokes)?);
        if rows.iter().any(|row| row.value == *value) {
            return Ok(());
        }
        // A `null` of the person's on this key is a row of nobody's: taking
        // its place loses nothing, and the new binding silences whatever the
        // `null` was silencing.
        if let Some(row) = rows.iter().find(|row| row.value.is_null()) {
            row.property.set_value(to_input(value));
            return Ok(());
        }
        match self.tables(context).into_iter().next() {
            // The key is free in the person's file: it joins their section.
            Some(table) if rows.is_empty() => {
                table.append(keystrokes, to_input(value));
            }
            // The key is another command's there (or there is no section): a
            // section of its own, so that nothing of theirs is replaced.
            _ => self.append_section(context, keystrokes, value),
        }
        Ok(())
    }

    fn unbind(&self, context: Option<&str>, keystrokes: &str) -> Result<(), EditError> {
        let mut rows = self.rows(context, &self.canonical(keystrokes)?).into_iter();
        match rows.next() {
            Some(first) => {
                first.property.set_value(CstInputValue::Null);
                rows.for_each(|row| row.property.remove());
            }
            None => match self.tables(context).into_iter().next() {
                Some(table) => {
                    table.append(keystrokes, CstInputValue::Null);
                }
                None => self.append_section(context, keystrokes, &Value::Null),
            },
        }
        Ok(())
    }

    fn reset_value(&self, context: Option<&str>, keystrokes: &str, command: Option<&str>, args: Option<&Value>) -> Result<(), EditError> {
        for row in self.rows(context, &self.canonical(keystrokes)?) {
            let (name, value) = match &row.value {
                Value::String(name) => (Some(name.as_str()), None),
                Value::Array(items) => (items.first().and_then(Value::as_str), items.get(1)),
                _ => (None, None),
            };
            if name == command && value == args {
                row.property.remove();
            }
        }
        self.prune();
        Ok(())
    }

    fn reset(
        &self,
        context: Option<&str>,
        keystrokes: &str,
        command: Option<&str>,
    ) -> Result<(), EditError> {
        for row in self.rows(context, &self.canonical(keystrokes)?) {
            let name = match &row.value {
                Value::String(name) => Some(name.as_str()),
                Value::Array(items) => items.first().and_then(Value::as_str),
                _ => None,
            };
            if command.is_none() || command == name {
                row.property.remove();
            }
        }
        self.prune();
        Ok(())
    }

    fn append_section(&self, context: Option<&str>, keystrokes: &str, value: &Value) {
        let mut fields = Vec::new();
        if let Some(context) = context {
            fields.push((
                "context".to_string(),
                CstInputValue::String(context.to_string()),
            ));
        }
        fields.push((
            "bindings".to_string(),
            CstInputValue::Object(vec![(keystrokes.to_string(), to_input(value))]),
        ));
        self.sections.append(CstInputValue::Object(fields));
    }

    /// A section left with no rows is removed — unless it holds a comment,
    /// which is the person's and may be all they wanted there.
    fn prune(&self) {
        for section in self
            .sections
            .elements()
            .iter()
            .filter_map(CstNode::as_object)
        {
            let Some(table) = section.object_value("bindings") else {
                continue;
            };
            let commented = |object: &CstObject| object.children().iter().any(CstNode::is_comment);
            if table.properties().is_empty() && !commented(&table) && !commented(&section) {
                section.remove();
            }
        }
    }
}
