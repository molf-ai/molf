//! `messages!("i18n")` — the plugin author's whole localisation setup.
//!
//! This is the same job the `build.rs` generator does, moved into a procedural
//! macro. A proc-macro is ordinary code that the compiler runs while expanding
//! the call, so it can read the author's `.ftl` files and emit one typed
//! function per message — no build script, no `OUT_DIR`, nothing to add to the
//! project but a single line.
//!
//! The one thing a macro does not get for free is rebuilding when a file it
//! read has changed: `cargo` watches sources, not whatever a macro happened to
//! open. The fix is the one `wit_bindgen` uses, and the comment in its source
//! says it plainly — "include a dummy `include_bytes!` for any files we read so
//! rustc knows that we depend on the contents of those files". So every
//! catalogue is emitted as an unused `const`, and editing a translation
//! rebuilds the crate.

use std::{collections::BTreeMap, fmt::Write as _, fs, path::Path};

use fluent_syntax::{ast, parser};
use proc_macro::TokenStream;

#[proc_macro]
pub fn messages(input: TokenStream) -> TokenStream {
    let directory = input.to_string().trim().trim_matches('"').to_string();
    let root = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let directory = Path::new(&root).join(directory);

    let english_path = directory.join("en.ftl");
    let english_source = match fs::read_to_string(&english_path) {
        Ok(source) => source,
        Err(error) => return error_at(&format!("{}: {error}", english_path.display())),
    };
    let english = match parser::parse(english_source.as_str()) {
        Ok(resource) => resource,
        Err((_, errors)) => {
            return error_at(&format!("{} is not valid Fluent: {errors:?}", english_path.display()));
        }
    };

    let mut generated = String::new();
    let mut catalogues = vec![english_path.clone()];

    // Same checks the build script did, and the same reason: the author should
    // learn about a broken translation while compiling, not a user while
    // reading.
    let expected = variables_by_message(&english);
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) => return error_at(&format!("{}: {error}", directory.display())),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "ftl") {
            continue;
        }
        catalogues.push(path.clone());
        let language = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
        if language == "en" {
            continue;
        }

        let Ok(source) = fs::read_to_string(&path) else {
            return error_at(&format!("cannot read {}", path.display()));
        };
        let translated = match parser::parse(source.as_str()) {
            Ok(resource) => resource,
            Err((_, errors)) => {
                return error_at(&format!("{} is not valid Fluent: {errors:?}", path.display()));
            }
        };

        for (key, variables) in variables_by_message(&translated) {
            match expected.get(&key) {
                None => {
                    return error_at(&format!(
                        "{language}.ftl translates `{key}`, which en.ftl does not have"
                    ));
                }
                Some(expected) if *expected != variables => {
                    return error_at(&format!(
                        "{language}.ftl: `{key}` substitutes {variables:?}, English uses {expected:?}"
                    ));
                }
                _ => {}
            }
        }
    }

    for entry in &english.body {
        let ast::Entry::Message(message) = entry else { continue };
        let key = message.id.name;

        let mut arguments: BTreeMap<String, &'static str> = BTreeMap::new();
        if let Some(comment) = &message.comment {
            for line in &comment.content {
                if let Some((name, kind)) = parse_argument(line) {
                    arguments.insert(name, kind);
                }
            }
        }
        if let Some(value) = &message.value {
            for name in selector_variables(value) {
                arguments.entry(name).or_insert("number");
            }
        }

        let function = key.replace('-', "_");
        let parameters: Vec<String> = arguments
            .iter()
            .map(|(name, kind)| match *kind {
                "number" => format!("{name}: f64"),
                _ => format!("{name}: impl Into<String>"),
            })
            .collect();
        let values: Vec<String> = arguments
            .iter()
            .map(|(name, kind)| match *kind {
                "number" => format!("(\"{name}\".to_string(), ArgValue::Number({name}))"),
                _ => format!("(\"{name}\".to_string(), ArgValue::Text({name}.into()))"),
            })
            .collect();

        let _ = write!(
            generated,
            "#[allow(dead_code)]\npub fn {function}({}) -> Message {{ Message {{ key: \"{key}\".to_string(), args: vec![{}] }} }}\n",
            parameters.join(", "),
            values.join(", ")
        );
    }

    // The dependency trick: unused constants that make the compiler watch the
    // catalogues.
    for (index, path) in catalogues.iter().enumerate() {
        let _ = write!(
            generated,
            "#[allow(dead_code)]\nconst _CATALOGUE_{index}: &[u8] = include_bytes!(r#\"{}\"#);\n",
            path.display()
        );
    }

    generated.parse().expect("generated code parses")
}

fn error_at(reason: &str) -> TokenStream {
    format!("compile_error!({reason:?});").parse().expect("error parses")
}

fn variables_by_message(resource: &ast::Resource<&str>) -> BTreeMap<String, Vec<String>> {
    let mut messages = BTreeMap::new();
    for entry in &resource.body {
        let ast::Entry::Message(message) = entry else { continue };
        let mut variables = Vec::new();
        if let Some(value) = &message.value {
            collect_variables(value, &mut variables);
        }
        variables.sort();
        variables.dedup();
        messages.insert(message.id.name.to_string(), variables);
    }
    messages
}

fn collect_variables(pattern: &ast::Pattern<&str>, into: &mut Vec<String>) {
    for element in &pattern.elements {
        let ast::PatternElement::Placeable { expression } = element else { continue };
        match expression {
            ast::Expression::Inline(ast::InlineExpression::VariableReference { id }) => {
                into.push(id.name.to_string())
            }
            ast::Expression::Select { selector, variants } => {
                if let ast::InlineExpression::VariableReference { id } = selector {
                    into.push(id.name.to_string());
                }
                for variant in variants {
                    collect_variables(&variant.value, into);
                }
            }
            _ => {}
        }
    }
}

/// `# $count (Number) - how many files are staged`
///
/// The `(Number)` / `(String)` spelling is not invented here: it is the
/// convention `fluent-typed` already uses, and following it means a catalogue
/// works with either tool.
fn parse_argument(line: &str) -> Option<(String, &'static str)> {
    let rest = line.trim().strip_prefix('$')?;
    let (name, rest) = rest.split_once(' ')?;
    let kind = if rest.trim_start().starts_with("(Number)") { "number" } else { "text" };
    Some((name.to_string(), kind))
}

fn selector_variables(pattern: &ast::Pattern<&str>) -> Vec<String> {
    let mut found = Vec::new();
    for element in &pattern.elements {
        let ast::PatternElement::Placeable { expression } = element else { continue };
        if let ast::Expression::Select { selector, .. } = expression {
            if let ast::InlineExpression::VariableReference { id } = selector {
                found.push(id.name.to_string());
            }
        }
    }
    found
}
