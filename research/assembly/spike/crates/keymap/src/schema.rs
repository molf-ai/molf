//! The schema that makes the user's editor complete command names for them.
//!
//! It is generated, never written: the list of commands is whatever the binary
//! linked in plus whatever plugins are installed, and a hand-written schema
//! would be wrong the moment either changes. This is the part that pays for
//! `$schema` in the first line of the file (D1).

use gpui::App;
use serde_json::{Value, json};

use crate::commands::{Commands, Source};

/// Build a JSON Schema for a keymap file.
///
/// A command with no arguments is a plain string; a command with arguments is
/// `[name, arguments]`, and its argument schema comes from the action's own
/// type — the same `schemars` derive that the action already carries. Plugin
/// commands have no type, so they appear as names only.
pub fn keymap_schema(cx: &App, commands: &Commands) -> Value {
    let mut generator = schemars::SchemaGenerator::default();
    let mut names = Vec::new();
    let mut with_arguments = Vec::new();

    for command in commands.all() {
        let name = command.name.as_str();
        let described = json!({
            "const": name,
            "description": command.title,
        });
        names.push(described);

        if command.source != Source::Builtin {
            continue;
        }
        if let Some(Some(schema)) = cx.action_schema_by_name(name, &mut generator) {
            with_arguments.push(json!({
                "type": "array",
                "prefixItems": [{ "const": name }, schema],
                "minItems": 2,
                "maxItems": 2,
            }));
        }
    }

    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "molf keymap",
        "type": "array",
        "items": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "context": {
                    "type": "string",
                    "description": "Where these keys apply, e.g. `Terminal && mode == alt`",
                },
                "bindings": {
                    "type": "object",
                    "additionalProperties": {
                        "oneOf": [
                            { "anyOf": names },
                            { "anyOf": with_arguments },
                            { "type": "null", "description": "Unbind this key" },
                        ],
                    },
                },
            },
        },
        "$defs": generator.take_definitions(true),
    })
}
