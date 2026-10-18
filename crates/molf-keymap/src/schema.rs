//! The schema that makes a person's editor complete command names for them
//! (S6, K1).
//!
//! Generated from the registry, never written: a hand-written list of commands
//! would be wrong the moment one is added. This is the part that pays for the
//! `$schema` line of `keymap.json`.

use std::{io, path::Path};

use serde_json::{Value, json};

use crate::{
    context::CONTEXTS,
    registry::{ArgType, Args, COMMANDS},
};

/// The file name under `schemas/`, the same as the file it describes.
pub const SCHEMA_FILE: &str = "keymap.json";

/// A command without arguments is a plain string; a command with arguments is
/// `[name, argument]`, and the argument's schema comes from the declaration.
pub fn keymap_schema() -> Value {
    let argument = |kind: &ArgType| match kind {
        ArgType::Number => json!({ "type": "integer", "minimum": 0 }),
        ArgType::String => json!({ "type": "string" }),
        ArgType::Choice(choices) => json!({ "enum": choices }),
    };

    let mut plain = Vec::new();
    let mut with_argument = Vec::new();
    for spec in COMMANDS {
        let arguments = match spec.args {
            Args::None => {
                plain.push(json!(spec.id));
                continue;
            }
            Args::Value(_, kind) => argument(&kind),
            Args::Fields(fields) => json!({
                "type": "object",
                "properties": fields.iter().map(|(name, kind)| (name.to_string(), argument(kind))).collect::<serde_json::Map<_, _>>(),
                "required": fields.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
                "additionalProperties": false,
            }),
        };
        with_argument.push(json!({
            "type": "array",
            "prefixItems": [{ "const": spec.id }, arguments],
            "items": false,
            "minItems": 2,
        }));
    }

    let mut actions = vec![json!({ "enum": plain })];
    actions.extend(with_argument);
    actions.push(json!({ "type": "null" }));

    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "flof keymap",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "$schema": { "type": "string" },
            "bindings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        // Suggestions, not a closed list: a predicate may
                        // combine names, and the widget library has its own.
                        "context": { "type": "string", "examples": CONTEXTS },
                        "bindings": {
                            "type": "object",
                            "additionalProperties": { "anyOf": actions },
                        },
                    },
                },
            },
        },
    })
}

/// Write the schema into `schemas_dir` unless it is already there unchanged.
pub fn write(schemas_dir: &Path) -> io::Result<bool> {
    molf_settings::schema::write_if_changed(&schemas_dir.join(SCHEMA_FILE), &keymap_schema())
}
