//! The schemas that make a person's editor explain the file back to them (S6).
//!
//! Generated from the same types that parse the files, so the two cannot
//! drift, and carrying the same defaults the binary ships (S2). Written next
//! to the config, where the `$schema` line of each file points.

use std::{fs, io, path::Path};

use schemars::generate::SchemaSettings;
use serde_json::{Value, json};

use molf_platform::{Platform, atomic};

use crate::{DaemonSettings, Document, GuiSettings, document};

/// The JSON Schema of one settings file on one platform.
pub fn document_schema<T: Document>(platform: Platform) -> Value {
    let generator = SchemaSettings::draft2020_12().into_generator();
    let mut schema = generator.into_root_schema_for::<T>().to_value();

    schema["title"] = json!(T::TITLE);
    schema["properties"]["$schema"] = json!({ "type": "string" });
    // Every key has a default, so none is required in the person's file; the
    // type says "required" only because the merged tree always has them all.
    strip_required(&mut schema);
    for key in T::absent_on(platform) {
        remove_property(&mut schema, key);
    }
    inject_defaults(&mut schema, &document::defaults::<T>(platform));
    schema
}

/// Write `settings.json` and `daemon.json` into `schemas_dir`. The keymap's
/// schema is written by the keymap crate with `write_if_changed`.
pub fn write_all(schemas_dir: &Path, platform: Platform) -> io::Result<()> {
    write_if_changed(&schemas_dir.join(GuiSettings::FILE_NAME), &document_schema::<GuiSettings>(platform))?;
    write_if_changed(&schemas_dir.join(DaemonSettings::FILE_NAME), &document_schema::<DaemonSettings>(platform))?;
    Ok(())
}

/// Write the schema unless the file already says exactly this. Returns whether
/// it wrote.
///
/// Both the window and the daemon call this on every start; rewriting an
/// identical file would wake every editor that has the schema open, and every
/// watcher on the config directory, for nothing.
pub fn write_if_changed(path: &Path, schema: &Value) -> io::Result<bool> {
    let mut text = serde_json::to_string_pretty(schema).map_err(io::Error::other)?;
    text.push('\n');
    if fs::read_to_string(path).is_ok_and(|existing| existing == text) {
        return Ok(false);
    }
    atomic::write(path, text.as_bytes())?;
    Ok(true)
}

fn strip_required(node: &mut Value) {
    match node {
        Value::Object(object) => {
            if object.get("type").is_some_and(|kind| kind == "object") {
                object.retain(|key, _| key != "required");
            }
            object.values_mut().for_each(strip_required);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_required),
        _ => {}
    }
}

/// The object schema that describes the section at `pointer`, following one
/// `$ref` into `$defs` if the property is a reference — or the reference
/// among the forms of a section that takes a shorthand too (`"tray": true`,
/// D413).
fn resolve(schema: &Value, pointer: &str) -> Option<String> {
    let mut pointer = pointer.to_string();
    // A reference to the shorthand's enum, and from it to the section: two
    // hops; the bound only keeps a cycle from hanging the start.
    for _ in 0..4 {
        let node = schema.pointer(&pointer)?;
        let reference =
            node.get("$ref").or_else(|| node.get("anyOf")?.as_array()?.iter().find_map(|form| form.get("$ref")));
        match reference.and_then(Value::as_str) {
            Some(reference) => pointer = reference.strip_prefix('#')?.to_string(),
            None => return Some(pointer),
        }
    }
    Some(pointer)
}

fn remove_property(schema: &mut Value, key: &str) {
    let mut pointer = String::new();
    let mut parts = key.split('.').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            if let Some(Value::Object(properties)) = schema.pointer_mut(&format!("{pointer}/properties")) {
                properties.retain(|name, _| name != part);
            }
            return;
        }
        match resolve(schema, &format!("{pointer}/properties/{part}")) {
            Some(next) => pointer = next,
            None => return,
        }
    }
}

/// Put the shipped default next to every leaf. A `default` beside a `$ref` is
/// valid in 2020-12, and it is the property — not the shared definition — that
/// has a default: two keys may share one type and differ in their defaults.
fn inject_defaults(schema: &mut Value, defaults: &Value) {
    fn walk(schema: &mut Value, pointer: &str, defaults: &Value) {
        let Some(object) = defaults.as_object() else {
            return;
        };
        for (key, value) in object {
            let property = format!("{pointer}/properties/{key}");
            if value.is_object() {
                if let Some(section) = resolve(schema, &property) {
                    walk(schema, &section, value);
                }
            } else if let Some(Value::Object(node)) = schema.pointer_mut(&property) {
                node.insert("default".to_string(), value.clone());
            }
        }
    }
    walk(schema, "", defaults);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_carries_the_shipped_defaults() {
        let schema = document_schema::<GuiSettings>(Platform::Linux);
        assert_eq!(schema["$defs"]["TerminalLook"]["properties"]["font_size"]["default"], 13);
        assert_eq!(schema["$defs"]["Sidebar"]["properties"]["side"]["default"], "left");
        assert_eq!(schema["$defs"]["Appearance"]["properties"]["dark"]["default"], "Tokyo Night");
        assert_eq!(schema["$defs"]["WindowLook"]["properties"]["opacity"]["default"], 1);
        assert!(schema["properties"]["$schema"].is_object());
        assert!(schema.get("required").is_none(), "a user file may omit everything");

        let daemon = document_schema::<DaemonSettings>(Platform::Linux);
        assert_eq!(daemon["properties"]["idle_exit_seconds"]["default"], 1);
        assert_eq!(daemon["$defs"]["TraySection"]["properties"]["visible"]["default"], true);
        assert!(daemon["$defs"]["TraySection"]["properties"].get("counts").is_none(), "not on Linux");
        let mac = document_schema::<DaemonSettings>(Platform::MacOs);
        assert_eq!(mac["$defs"]["TraySection"]["properties"]["counts"]["default"], true);
        assert_eq!(daemon["$defs"]["Agents"]["properties"]["names_from_prompt"]["default"], true);
        assert_eq!(daemon["$defs"]["Agents"]["properties"]["names_from_agent"]["default"], true);
    }

    #[test]
    fn schema_describes_the_palette() {
        let schema = document_schema::<GuiSettings>(Platform::Linux);
        let palette = &schema["$defs"]["TerminalLook"]["properties"]["palette"];
        let text = palette.to_string();
        assert!(text.contains("\"minItems\":16") && text.contains("\"maxItems\":16"), "{text}");
        assert!(text.contains("#[0-9a-fA-F]{6}"), "{text}");
    }

    #[test]
    fn the_rules_of_the_values_are_in_the_schema() {
        let schema = document_schema::<GuiSettings>(Platform::Linux);
        let size = &schema["$defs"]["TerminalLook"]["properties"]["font_size"];
        assert_eq!(size["exclusiveMinimum"], 0, "{size}");
        let opacity = &schema["$defs"]["WindowLook"]["properties"]["opacity"];
        assert_eq!((opacity["minimum"].as_f64(), opacity["maximum"].as_f64()), (Some(0.5), Some(1.0)), "{opacity}");
        let daemon = document_schema::<DaemonSettings>(Platform::Linux);
        let shell = daemon["$defs"]["TerminalService"]["properties"]["shell"].to_string();
        assert!(shell.contains("\"minLength\":1"), "{shell}");
    }

    #[test]
    fn macos_has_no_primary_selection_knob() {
        let linux = document_schema::<GuiSettings>(Platform::Linux);
        let macos = document_schema::<GuiSettings>(Platform::MacOs);
        let knob = |schema: &Value| schema["$defs"]["TerminalLook"]["properties"].get("primary_selection").is_some();
        assert!(knob(&linux));
        assert!(!knob(&macos));
    }

    #[test]
    fn linux_has_no_option_as_alt_knob() {
        let linux = document_schema::<DaemonSettings>(Platform::Linux);
        let macos = document_schema::<DaemonSettings>(Platform::MacOs);
        let knob = |schema: &Value| schema["$defs"]["TerminalService"]["properties"].get("option_as_alt").is_some();
        assert!(!knob(&linux));
        assert!(knob(&macos));
    }

    #[test]
    fn schemas_are_written_once() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("schemas");
        write_all(&dir, Platform::Linux).unwrap();

        let path = dir.join("settings.json");
        let schema = document_schema::<GuiSettings>(Platform::Linux);
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        assert!(!write_if_changed(&path, &schema).unwrap(), "same content is not rewritten");
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);

        assert!(write_if_changed(&path, &document_schema::<GuiSettings>(Platform::MacOs)).unwrap());
        assert!(dir.join("daemon.json").exists());
    }
}
