//! The schema that makes the user's editor explain the file back to them.
//!
//! Sections register themselves; the schema is assembled from whatever is
//! registered at the moment it is asked for. That is the only way a plugin's
//! settings can be completed and validated in an editor that knows nothing
//! about the plugin: the host writes the file out and points `$schema` at it.

use std::collections::BTreeMap;

use schemars::{JsonSchema, SchemaGenerator};
use serde_json::{Value, json};

/// One named section of `settings.json`.
#[derive(Default)]
pub struct Sections {
    core: BTreeMap<String, Value>,
    plugins: BTreeMap<String, Value>,
    generator: SchemaGenerator,
}

impl Sections {
    /// A subsystem registers its own type. The schema comes from the same
    /// struct that will later parse the section, so the two cannot drift.
    pub fn register<T: JsonSchema>(&mut self, name: &str) {
        let schema = self.generator.subschema_for::<T>();
        self.core.insert(name.to_string(), schema.to_value());
    }

    /// A plugin registers a schema it wrote by hand in its manifest. The host
    /// has no type for it and does not need one — it only has to nest it under
    /// the plugin's id so nothing can collide.
    pub fn register_plugin(&mut self, id: &str, schema: Value) {
        self.plugins.insert(id.to_string(), schema);
    }

    pub fn build(&mut self) -> Value {
        let mut properties: BTreeMap<String, Value> = self.core.clone().into_iter().collect();

        // Plugins live under one roof rather than at the top level. VSCode puts
        // extension keys beside built-in ones (`myExt.setting`), which reads
        // well until two extensions and the host argue over a name; a single
        // `plugins` object makes ownership obvious and collisions impossible.
        properties.insert(
            "plugins".to_string(),
            json!({
                "type": "object",
                "description": "Settings of installed plugins, by plugin id",
                "properties": self.plugins.clone().into_iter().collect::<BTreeMap<_, _>>(),
                "additionalProperties": true,
            }),
        );
        properties.insert("$schema".to_string(), json!({ "type": "string" }));

        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "title": "molf settings",
            "type": "object",
            "properties": properties,
            "additionalProperties": false,
            "$defs": self.generator.definitions().clone(),
        })
    }
}
