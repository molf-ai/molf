//! The catalogue gate (D11): what `fl!` cannot check, this test does.

use std::{collections::BTreeMap, fs, path::Path};

use fluent_syntax::{ast, parser};

fn messages(path: &Path) -> BTreeMap<String, Vec<String>> {
    let source = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let resource = parser::parse(source.as_str()).unwrap_or_else(|(_, errors)| panic!("{}: {errors:?}", path.display()));
    let mut out = BTreeMap::new();
    for entry in &resource.body {
        let ast::Entry::Message(message) = entry else { continue };
        let mut variables = Vec::new();
        if let Some(value) = &message.value {
            collect(value, &mut variables);
        }
        variables.sort();
        variables.dedup();
        out.insert(message.id.name.to_string(), variables);
    }
    out
}

fn collect(pattern: &ast::Pattern<&str>, into: &mut Vec<String>) {
    for element in &pattern.elements {
        let ast::PatternElement::Placeable { expression } = element else { continue };
        match expression {
            ast::Expression::Inline(inline) => inline_var(inline, into),
            ast::Expression::Select { selector, variants } => {
                inline_var(selector, into);
                for variant in variants {
                    collect(&variant.value, into);
                }
            }
        }
    }
}

fn inline_var(inline: &ast::InlineExpression<&str>, into: &mut Vec<String>) {
    if let ast::InlineExpression::VariableReference { id } = inline {
        into.push(id.name.to_string());
    }
}

fn rust_sources(dir: &Path, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).expect("src").flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(fs::read_to_string(&path).expect("read"));
        }
    }
}

fn keys_used() -> Vec<String> {
    let mut sources = Vec::new();
    rust_sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut sources);
    let mut used = Vec::new();
    for text in sources {
        let mut rest = text.as_str();
        while let Some(start) = rest.find("t!(") {
            rest = rest[start + 3..].trim_start();
            let Some(after_quote) = rest.strip_prefix('"') else { continue };
            rest = after_quote;
            if let Some(end) = rest.find('"') {
                used.push(rest[..end].to_string());
                rest = &rest[end..];
            }
        }
    }
    used.sort();
    used.dedup();
    used
}

#[test]
fn every_message_in_the_catalogue_is_shown_by_the_code() {
    let english = messages(&Path::new(env!("CARGO_MANIFEST_DIR")).join("i18n/en/molf-window.ftl"));
    let used = keys_used();
    let dead: Vec<&String> = english.keys().filter(|key| !used.contains(key)).collect();
    assert!(dead.is_empty(), "in the catalogue but never shown: {dead:?}");
}
