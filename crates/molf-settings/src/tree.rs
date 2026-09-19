//! Walking `serde_json::Value` by dotted keys.
//!
//! Dotted strings are how keys are *named* to people and to the interface
//! (`terminal.font_size`). Edits carry their path as a list instead, so a key
//! that contains a dot can still be written exactly.

use serde_json::Value;

pub(crate) fn get<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.')
        .try_fold(tree, |node, part| node.as_object()?.get(part))
}

/// Put `value` at `key`. The parents exist in every tree this is used on (they
/// come from the defaults), so a missing parent means "nothing to do".
pub(crate) fn set(tree: &mut Value, key: &str, value: Value) {
    let (parents, last) = match key.rsplit_once('.') {
        Some((parents, last)) => (Some(parents), last),
        None => (None, key),
    };
    let mut node = tree;
    if let Some(parents) = parents {
        for part in parents.split('.') {
            match node.as_object_mut().and_then(|object| object.get_mut(part)) {
                Some(child) => node = child,
                None => return,
            }
        }
    }
    if let Some(object) = node.as_object_mut() {
        object.insert(last.to_string(), value);
    }
}

pub(crate) fn remove(tree: &mut Value, key: &str) {
    let (parents, last) = match key.rsplit_once('.') {
        Some((parents, last)) => (Some(parents), last),
        None => (None, key),
    };
    let mut node = tree;
    if let Some(parents) = parents {
        for part in parents.split('.') {
            match node.as_object_mut().and_then(|object| object.get_mut(part)) {
                Some(child) => node = child,
                None => return,
            }
        }
    }
    if let Some(object) = node.as_object_mut() {
        // `retain` keeps the order of the remaining keys whether or not some
        // other crate switched serde_json to its order-preserving map, where
        // `remove` is a swap.
        object.retain(|name, _| name != last);
    }
}

/// Every key that holds something other than a non-empty object.
pub(crate) fn leaves(tree: &Value) -> Vec<String> {
    fn walk(node: &Value, path: &str, out: &mut Vec<String>) {
        match node.as_object() {
            Some(object) if !object.is_empty() || path.is_empty() => {
                for (key, child) in object {
                    let child_path = if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    walk(child, &child_path, out);
                }
            }
            _ => out.push(path.to_string()),
        }
    }
    let mut out = Vec::new();
    walk(tree, "", &mut out);
    out
}

/// Objects merge key by key; everything else replaces.
///
/// Arrays replace rather than concatenate, and that is a decision, not an
/// omission: a person who lists sixteen colours means those sixteen, not "the
/// defaults plus sixteen" (S3).
pub(crate) fn merge(into: &mut Value, from: &Value) {
    match (into, from) {
        (Value::Object(target), Value::Object(source)) => {
            for (key, value) in source {
                match target.get_mut(key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        target.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (target, source) => *target = source.clone(),
    }
}
