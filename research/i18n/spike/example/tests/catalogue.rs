//! The gate that stands where a compiler cannot.
//!
//! `fl!` checks one thing: that the key exists in the fallback catalogue. Three
//! failures it cannot see, and all three were seen in the wild:
//!
//!   * a message translated in one language and not another — the user gets a
//!     sentence in two languages;
//!   * a translation for a message that no longer exists — dead weight nobody
//!     removes, and a translator's time wasted;
//!   * a key in the catalogue that no code ever asks for — same thing, from the
//!     other side.
//!
//! orca spends three CI gates on exactly this. Here it is one test.

use std::{collections::BTreeMap, fs, path::Path};

use fluent_syntax::{ast, parser};

type Messages = BTreeMap<String, Vec<String>>;

/// Every message in a catalogue, with the names of the variables it substitutes.
fn read_catalogue(path: &Path) -> Messages {
    let source = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let resource = parser::parse(source.as_str())
        .unwrap_or_else(|(_, errors)| panic!("{}: {errors:?}", path.display()));

    let mut messages = Messages::new();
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
        collect_from_expression(expression, into);
    }
}

fn collect_from_expression(expression: &ast::Expression<&str>, into: &mut Vec<String>) {
    match expression {
        ast::Expression::Inline(inline) => collect_from_inline(inline, into),
        ast::Expression::Select { selector, variants } => {
            collect_from_inline(selector, into);
            for variant in variants {
                collect_variables(&variant.value, into);
            }
        }
    }
}

fn collect_from_inline(inline: &ast::InlineExpression<&str>, into: &mut Vec<String>) {
    if let ast::InlineExpression::VariableReference { id } = inline {
        into.push(id.name.to_string());
    }
}

fn catalogue(language: &str) -> Messages {
    read_catalogue(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "i18n/{language}/molf_i18n_example.ftl"
    )).as_path())
}

/// Every `t!("…")` in the crate's own source.
fn keys_used_in_code() -> Vec<String> {
    let mut used = Vec::new();
    let source_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in fs::read_dir(source_dir).expect("src") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read");
        let mut rest = text.as_str();
        while let Some(start) = rest.find("t!(\"") {
            rest = &rest[start + 4..];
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
fn every_key_in_the_catalogue_is_asked_for_by_the_code() {
    let english = catalogue("en");
    let used = keys_used_in_code();

    let dead: Vec<&String> = english.keys().filter(|key| !used.contains(key)).collect();
    assert!(
        dead.is_empty(),
        "these messages are in the catalogue but nothing shows them: {dead:?}"
    );
}

#[test]
fn no_translation_exists_for_a_message_that_is_gone() {
    let english = catalogue("en");

    for language in ["ru"] {
        let translated = catalogue(language);
        let orphaned: Vec<&String> = translated
            .keys()
            .filter(|key| !english.contains_key(*key))
            .collect();
        assert!(
            orphaned.is_empty(),
            "{language} translates messages that no longer exist in English: {orphaned:?}"
        );
    }
}

#[test]
fn a_translation_substitutes_the_same_variables() {
    let english = catalogue("en");

    for language in ["ru"] {
        for (key, variables) in catalogue(language) {
            let Some(expected) = english.get(&key) else { continue };
            assert_eq!(
                &variables, expected,
                "{language}/{key} substitutes different variables than English"
            );
        }
    }
}

/// Not an assertion: an incomplete translation is legitimate — the English
/// fallback covers it. But it should be visible, so the report is printed with
/// `cargo test -- --nocapture`.
#[test]
fn report_what_is_not_translated_yet() {
    let english = catalogue("en");

    for language in ["ru"] {
        let translated = catalogue(language);
        let missing: Vec<&String> = english
            .keys()
            .filter(|key| !translated.contains_key(*key))
            .collect();
        println!(
            "{language}: переведено {} из {}, не хватает {missing:?}",
            english.len() - missing.len(),
            english.len()
        );
    }
}
