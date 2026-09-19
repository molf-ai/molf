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

/// Keys the code shows: every literal handed to `t!`, however the call is
/// wrapped across lines, plus the command labels the registry names (K10) —
/// those are shown through `i18n::label`, by a key that is data, so the gate
/// is the only thing that can vouch for them.
fn keys_used() -> Vec<String> {
    let mut sources = Vec::new();
    rust_sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut sources);
    let mut used: Vec<String> = molf_keymap::registry::label_keys().into_iter().map(str::to_string).collect();
    for text in sources {
        let mut rest = text.as_str();
        while let Some(start) = rest.find("t!(") {
            rest = &rest[start + 3..];
            let trimmed = rest.trim_start();
            if let Some(literal) = trimmed.strip_prefix('"')
                && let Some(end) = literal.find('"')
            {
                used.push(literal[..end].to_string());
            }
        }
    }
    used.sort();
    used.dedup();
    used
}

fn english() -> BTreeMap<String, Vec<String>> {
    messages(&Path::new(env!("CARGO_MANIFEST_DIR")).join("i18n/en/molf.ftl"))
}

#[test]
fn every_message_in_the_catalogue_is_shown_by_the_code() {
    let english = english();
    let used = keys_used();
    let dead: Vec<&String> = english.keys().filter(|key| !used.contains(key)).collect();
    assert!(dead.is_empty(), "in the catalogue but never shown: {dead:?}");
}

/// `fl!` checks literals at compile time; a command's label is named by the
/// registry, so this is where a missing one is caught.
#[test]
fn every_command_label_the_registry_names_has_a_message() {
    let english = english();
    let missing: Vec<&str> = molf_keymap::registry::label_keys().into_iter().filter(|key| !english.contains_key(*key)).collect();
    assert!(missing.is_empty(), "commands without a label in the catalogue: {missing:?}");
}

/// A translation may lag behind English (what is missing falls back, phrase by
/// phrase), but it may not keep a message English no longer has, and it may
/// not substitute other variables than English does (L6).
#[test]
fn translations_follow_the_english_catalogue() {
    let english = english();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("i18n");
    for entry in fs::read_dir(&root).expect("i18n").flatten() {
        let language = entry.file_name().to_string_lossy().into_owned();
        let file = entry.path().join("molf.ftl");
        if language == "en" || !file.is_file() {
            continue;
        }
        let translated = messages(&file);
        let orphans: Vec<&String> = translated.keys().filter(|key| !english.contains_key(*key)).collect();
        assert!(orphans.is_empty(), "{language}: translations of messages that are gone: {orphans:?}");
        for (key, variables) in &translated {
            assert_eq!(variables, &english[key], "{language}: `{key}` substitutes other variables than English");
        }
        let untranslated = english.keys().filter(|key| !translated.contains_key(*key)).count();
        // A report, not a failure.
        println!("{language}: {untranslated} of {} messages fall back to English", english.len());
    }
}
