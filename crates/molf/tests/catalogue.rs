//! The catalogue gate (D11): what `fl!` cannot check, this test does — for
//! the window's catalogue and for `molf-server`'s, which is checked from
//! here so that the gate stays one file.

use std::{collections::BTreeMap, fs, path::Path};

use fluent_syntax::{ast, parser};

fn messages(path: &Path) -> BTreeMap<String, Vec<String>> {
    let source = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let resource =
        parser::parse(source.as_str()).unwrap_or_else(|(_, errors)| panic!("{}: {errors:?}", path.display()));
    let mut out = BTreeMap::new();
    for entry in &resource.body {
        let ast::Entry::Message(message) = entry else { continue };
        let mut variables = Vec::new();
        // An attribute is shown with its message and takes the same
        // arguments, so its variables count as the message's.
        for pattern in message.value.iter().chain(message.attributes.iter().map(|a| &a.value)) {
            collect(pattern, &mut variables);
        }
        variables.sort();
        variables.dedup();
        out.insert(message.id.name.to_string(), variables);
    }
    out
}

fn collect(pattern: &ast::Pattern<&str>, into: &mut Vec<String>) {
    for element in &pattern.elements {
        if let ast::PatternElement::Placeable { expression } = element {
            expression_vars(expression, into);
        }
    }
}

fn expression_vars(expression: &ast::Expression<&str>, into: &mut Vec<String>) {
    match expression {
        ast::Expression::Inline(inline) => inline_vars(inline, into),
        ast::Expression::Select { selector, variants } => {
            inline_vars(selector, into);
            for variant in variants {
                collect(&variant.value, into);
            }
        }
    }
}

/// Variables anywhere in an expression: `{ $n }`, and also inside the
/// arguments of a function (`NUMBER($count)`) or a term.
fn inline_vars(inline: &ast::InlineExpression<&str>, into: &mut Vec<String>) {
    fn arguments(arguments: &ast::CallArguments<&str>, into: &mut Vec<String>) {
        for argument in arguments.positional.iter().chain(arguments.named.iter().map(|named| &named.value)) {
            inline_vars(argument, into);
        }
    }
    match inline {
        ast::InlineExpression::VariableReference { id } => into.push(id.name.to_string()),
        ast::InlineExpression::FunctionReference { arguments: args, .. } => arguments(args, into),
        ast::InlineExpression::TermReference { arguments: Some(args), .. } => arguments(args, into),
        ast::InlineExpression::Placeable { expression } => expression_vars(expression, into),
        _ => {}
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
/// wrapped across lines, plus the command labels the registry names (C10) —
/// those are shown by a key that is data, so the gate is the only thing that
/// can vouch for them.
fn keys_used(catalogue: &Catalogue) -> Vec<String> {
    let mut sources = Vec::new();
    rust_sources(&catalogue.root().join("src"), &mut sources);
    let mut used: Vec<String> = match catalogue {
        Catalogue::Window => molf_keymap::label_keys().into_iter().map(str::to_string).collect(),
        Catalogue::Server => Vec::new(),
    };
    for text in sources {
        used.extend(t_calls(&text));
    }
    used.sort();
    used.dedup();
    used
}

/// The first argument of every `t!(` in code: not in a comment, not inside a
/// string, and not the tail of another macro's name (`print!(`, `concat!(`).
/// A lexer this small is enough because the gate reads only our own sources.
fn t_calls(source: &str) -> Vec<String> {
    let bytes = source.as_bytes();
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i = source[i..].find('\n').map_or(bytes.len(), |end| i + end);
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = source[i + 2..].find("*/").map_or(bytes.len(), |end| i + 2 + end + 2);
            }
            b'"' => i = string_end(bytes, i + 1),
            // A raw string, `r"…"` or `r#"…"#`, where the `r` starts a token.
            b'r' if !ident_before(bytes, i) && matches!(bytes.get(i + 1), Some(b'"' | b'#')) => {
                let hashes = bytes[i + 1..].iter().take_while(|b| **b == b'#').count();
                if bytes.get(i + 1 + hashes) == Some(&b'"') {
                    let close = format!("\"{}", "#".repeat(hashes));
                    let start = i + 2 + hashes;
                    i = source[start..].find(&close).map_or(bytes.len(), |end| start + end + close.len());
                } else {
                    i += 1;
                }
            }
            // A character literal, so that `'"'` does not open a string. A
            // lifetime has no closing quote and is stepped over.
            b'\'' => {
                i = match (bytes.get(i + 1), bytes.get(i + 2)) {
                    (Some(b'\\'), _) => source[i + 3..].find('\'').map_or(bytes.len(), |end| i + 3 + end + 1),
                    (Some(_), Some(b'\'')) => i + 3,
                    _ => i + 1,
                };
            }
            b't' if !ident_before(bytes, i) && source[i..].starts_with("t!(") => {
                let rest = source[i + 3..].trim_start();
                if let Some(literal) = rest.strip_prefix('"')
                    && let Some(end) = literal.find('"')
                {
                    keys.push(literal[..end].to_string());
                }
                i += 3;
            }
            _ => i += 1,
        }
    }
    keys
}

/// Just past the end of the string whose opening quote is before `i`.
fn string_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

fn ident_before(bytes: &[u8], i: usize) -> bool {
    i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
}

/// The crates with a catalogue of their own.
enum Catalogue {
    Window,
    Server,
}

impl Catalogue {
    const ALL: [Catalogue; 2] = [Catalogue::Window, Catalogue::Server];

    fn root(&self) -> std::path::PathBuf {
        let molf = Path::new(env!("CARGO_MANIFEST_DIR"));
        match self {
            Catalogue::Window => molf.to_path_buf(),
            Catalogue::Server => molf.join("../molf-server"),
        }
    }

    fn file(&self) -> &'static str {
        match self {
            Catalogue::Window => "molf.ftl",
            Catalogue::Server => "molf-server.ftl",
        }
    }
}

fn english(catalogue: &Catalogue) -> BTreeMap<String, Vec<String>> {
    messages(&catalogue.root().join("i18n/en").join(catalogue.file()))
}

#[test]
fn the_gate_reads_only_calls_of_t() {
    let source = r##"
        print!("print-key"); concat!("concat-key"); format!("{}", 'x');
        // t!("commented-key")
        /* t!("block-key") */
        let s = "t!(\"quoted-key\")"; let c = '"'; let e = '\'';
        let r = r#"t!("raw-key")"#;
        let shown = t!("shown-key", n = 1);
        let also = t!(
            "wrapped-key"
        );
    "##;
    assert_eq!(t_calls(source), vec!["shown-key", "wrapped-key"]);
}

#[test]
fn variables_are_found_in_attributes_and_function_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x.ftl");
    fs::write(&file, "count = { NUMBER($count) } items\n    .title = of { $total }\n").unwrap();
    assert_eq!(messages(&file)["count"], vec!["count".to_string(), "total".to_string()]);
}

#[test]
fn every_message_in_the_catalogue_is_shown_by_the_code() {
    for catalogue in Catalogue::ALL {
        let english = english(&catalogue);
        let used = keys_used(&catalogue);
        let dead: Vec<&String> = english.keys().filter(|key| !used.contains(key)).collect();
        assert!(dead.is_empty(), "{}: in the catalogue but never shown: {dead:?}", catalogue.file());
    }
}

/// `fl!` checks literals at compile time; a command's label is named by the
/// registry, so this is where a missing one is caught.
#[test]
fn every_command_label_the_registry_names_has_a_message() {
    let english = english(&Catalogue::Window);
    let missing: Vec<&str> = molf_keymap::label_keys().into_iter().filter(|key| !english.contains_key(*key)).collect();
    assert!(missing.is_empty(), "commands without a label in the catalogue: {missing:?}");
}

/// A translation may lag behind English (what is missing falls back, phrase by
/// phrase), but it may not keep a message English no longer has, and it may
/// not substitute other variables than English does (TS8).
#[test]
fn translations_follow_the_english_catalogue() {
    for catalogue in Catalogue::ALL {
        translations_follow(&catalogue);
    }
}

fn translations_follow(catalogue: &Catalogue) {
    let english = english(catalogue);
    let root = catalogue.root().join("i18n");
    for entry in fs::read_dir(&root).expect("i18n").flatten() {
        let language = entry.file_name().to_string_lossy().into_owned();
        let file = entry.path().join(catalogue.file());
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
