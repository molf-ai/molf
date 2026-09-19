//! The language registry (V6): an id, how a file is recognised as that
//! language, and which grammar highlights it.
//!
//! A table rather than code, because V7 extends exactly this: a language
//! package adds rows and a grammar, not behaviour.

use std::path::Path;

/// What a file is when nothing claims it, and the way to switch highlighting
/// off by hand. Listed like any other language so a picker can offer it.
pub(crate) const PLAIN: &str = "plain";

/// A grammar as the highlighter knows it. Several languages may share one
/// (JSONC is parsed by the JSON grammar, which accepts comments).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Grammar {
    Rust,
    Json,
    Toml,
    Markdown,
    /// Not a language of its own: the block grammar injects it into every
    /// paragraph.
    MarkdownInline,
    Bash,
}

pub(crate) struct Language {
    pub id: &'static str,
    pub grammar: Option<Grammar>,
    /// Whole file names, compared exactly.
    names: &'static [&'static str],
    /// Without the dot, compared without regard to ASCII case. May contain a
    /// dot (`d.ts`-style); the longest match wins.
    extensions: &'static [&'static str],
    /// Interpreters in a `#!` line.
    interpreters: &'static [&'static str],
    /// What a fenced code block or another grammar's injection may call it.
    aliases: &'static [&'static str],
}

/// Order matters only as the last tie-break of `detect`.
static LANGUAGES: &[Language] = &[
    Language { id: PLAIN, grammar: None, names: &[], extensions: &[], interpreters: &[], aliases: &["text", "txt"] },
    Language {
        id: "rust",
        grammar: Some(Grammar::Rust),
        names: &[],
        extensions: &["rs"],
        interpreters: &[],
        aliases: &["rs"],
    },
    Language {
        id: "json",
        grammar: Some(Grammar::Json),
        names: &["flake.lock", ".prettierrc", ".babelrc"],
        extensions: &["json", "webmanifest"],
        interpreters: &[],
        aliases: &[],
    },
    Language {
        id: "jsonc",
        grammar: Some(Grammar::Json),
        names: &["tsconfig.json", "jsconfig.json", "devcontainer.json"],
        extensions: &["jsonc", "code-workspace"],
        interpreters: &[],
        aliases: &["json5"],
    },
    Language {
        id: "toml",
        grammar: Some(Grammar::Toml),
        names: &["Cargo.lock", "uv.lock", "poetry.lock"],
        extensions: &["toml"],
        interpreters: &[],
        aliases: &[],
    },
    Language {
        id: "markdown",
        grammar: Some(Grammar::Markdown),
        names: &[],
        extensions: &["md", "markdown", "mdown"],
        interpreters: &[],
        aliases: &["md"],
    },
    Language {
        id: "shell",
        grammar: Some(Grammar::Bash),
        names: &[
            ".bashrc",
            ".bash_profile",
            ".bash_logout",
            ".profile",
            ".zshrc",
            ".zshenv",
            ".zprofile",
            ".envrc",
            "PKGBUILD",
        ],
        extensions: &["sh", "bash", "zsh", "ksh"],
        interpreters: &["sh", "bash", "zsh", "dash", "ksh", "ash"],
        aliases: &["sh", "bash", "zsh", "console"],
    },
];

pub(crate) fn ids() -> Vec<String> {
    LANGUAGES.iter().map(|language| language.id.to_string()).collect()
}

pub(crate) fn by_id(id: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|language| language.id == id)
}

/// For an injection: `rust` in a fenced block, `markdown_inline` from the
/// block grammar. Unknown names highlight as nothing.
pub(crate) fn grammar_for_injection(name: &str) -> Option<Grammar> {
    if name == "markdown_inline" {
        return Some(Grammar::MarkdownInline);
    }
    let name = name.to_ascii_lowercase();
    LANGUAGES.iter().find(|language| language.id == name || language.aliases.contains(&name.as_str()))?.grammar
}

/// The automatic choice. When several languages claim a file the order is
/// fixed, so the same file never flips between two of them (V6):
///
/// 1. the whole file name — `Cargo.lock` is TOML and `flake.lock` is JSON,
///    whatever `.lock` might mean;
/// 2. the longest extension that matches;
/// 3. the interpreter of a `#!` first line;
/// 4. within one step, the language listed first in the table.
///
/// The person's override goes around all of this.
pub(crate) fn detect(path: &Path, text: &str) -> &'static str {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    if let Some(language) = LANGUAGES.iter().find(|language| language.names.contains(&name.as_ref())) {
        return language.id;
    }

    let lowered = name.to_ascii_lowercase();
    let mut best: Option<(usize, &Language)> = None;
    for language in LANGUAGES {
        for extension in language.extensions {
            let matches = lowered.strip_suffix(extension).is_some_and(|stem| stem.len() > 1 && stem.ends_with('.'));
            if matches && best.is_none_or(|(length, _)| extension.len() > length) {
                best = Some((extension.len(), language));
            }
        }
    }
    if let Some((_, language)) = best {
        return language.id;
    }

    if let Some(interpreter) = interpreter_of(text)
        && let Some(language) = LANGUAGES.iter().find(|language| language.interpreters.contains(&interpreter))
    {
        return language.id;
    }
    PLAIN
}

/// The language a document is shown in: the person's choice when there is
/// one, the automatic choice otherwise. An override that names nothing known
/// is plain text — the person asked for "not what you guessed", and guessing
/// again would ignore that.
pub(crate) fn resolve(language_override: Option<&str>, path: &Path, text: &str) -> &'static str {
    match language_override {
        Some(id) => by_id(id).map_or(PLAIN, |language| language.id),
        None => detect(path, text),
    }
}

/// `#!/usr/bin/env -S bash -e` → `bash`; `#!/bin/sh` → `sh`.
fn interpreter_of(text: &str) -> Option<&str> {
    let line = text.lines().next()?.strip_prefix("#!")?;
    let mut words = line.split_whitespace().map(|word| word.rsplit('/').next().unwrap_or(word));
    let first = words.next()?;
    if first != "env" {
        return Some(first);
    }
    words.find(|word| !word.starts_with('-') && !word.contains('='))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_name_beats_an_extension_and_an_extension_beats_the_first_line() {
        assert_eq!(detect(Path::new("src/main.rs"), ""), "rust");
        assert_eq!(detect(Path::new("Cargo.lock"), ""), "toml");
        assert_eq!(detect(Path::new("flake.lock"), ""), "json");
        assert_eq!(detect(Path::new("tsconfig.json"), ""), "jsonc");
        assert_eq!(detect(Path::new("other.json"), ""), "json");
        assert_eq!(detect(Path::new("README.MD"), ""), "markdown");
        assert_eq!(detect(Path::new("notes.md"), "#!/bin/sh\n"), "markdown");
    }

    #[test]
    fn a_script_without_an_extension_is_known_by_its_interpreter() {
        assert_eq!(detect(Path::new("run"), "#!/bin/sh\necho hi\n"), "shell");
        assert_eq!(detect(Path::new("run"), "#!/usr/bin/env -S bash -e\n"), "shell");
        assert_eq!(detect(Path::new("run"), "#!/usr/bin/env python3\n"), PLAIN);
        assert_eq!(detect(Path::new("run"), "echo hi\n"), PLAIN);
    }

    #[test]
    fn a_bare_extension_is_a_name_not_an_extension() {
        // `.json` is a dotfile called "json", and `rs` is a file called "rs".
        assert_eq!(detect(Path::new(".json"), ""), PLAIN);
        assert_eq!(detect(Path::new("rs"), ""), PLAIN);
    }

    #[test]
    fn injections_find_a_grammar_by_id_or_alias() {
        assert_eq!(grammar_for_injection("Rust"), Some(Grammar::Rust));
        assert_eq!(grammar_for_injection("sh"), Some(Grammar::Bash));
        assert_eq!(grammar_for_injection("markdown_inline"), Some(Grammar::MarkdownInline));
        assert_eq!(grammar_for_injection("html"), None);
        assert_eq!(grammar_for_injection("text"), None);
    }
}
