//! The quotings a hook command line passes through on its way to a CLI.
//!
//! Codex takes a hook as a *shell string* inside a *TOML value* given on the
//! command line by a *shell script* — three layers, each with its own rules
//! (DM15). Claude Code needs none of it: its exec form takes argv as a JSON
//! array.
//!
//! The innermost layer is read by the user's `$SHELL`, and no spelling is read
//! the same way by every shell: inside single quotes fish takes `\\` and `\'`
//! for escapes where a POSIX shell takes nothing for one, and nushell or elvish
//! have rules of their own. So that layer is never quoted — a path that would
//! need it is refused (see `codex`), and [`plain_path`] says what needs
//! nothing. The outer two are ours to know: [`sh`] for the shim's `/bin/sh`,
//! [`toml_basic`] for Codex's parser.

/// An absolute path that every shell a user might have as `$SHELL` reads as
/// itself, unquoted: nothing that splits, expands, globs, escapes or comments.
/// Narrower than [`sh`]'s plain words on purpose — `%`, `@` and `=` mean
/// something to one shell or another.
pub(crate) fn plain_path(path: &str) -> bool {
    path.starts_with('/')
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | ':' | ',' | '.' | '/' | '-'))
}

/// One word for a POSIX shell — the shim's `/bin/sh`, and only that. Single
/// quotes switch off every expansion, and the only character they cannot hold
/// is the single quote itself, which is written as `'\''`: close, an escaped
/// quote, open again.
pub(crate) fn sh(word: &str) -> String {
    let plain = !word.is_empty()
        && word.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '%' | '+' | '=' | ':' | ',' | '.' | '/' | '-')
        });
    if plain {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// A TOML basic string. The command in it needs no escaping today — its path is
/// plain — but a TOML value is spelled whole or not at all.
pub(crate) fn toml_basic(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_words_stay_readable() {
        assert_eq!(sh("/run/user/1000/molf/molf-hook"), "/run/user/1000/molf/molf-hook");
        assert_eq!(sh("hooks.Stop=1"), "hooks.Stop=1");
    }

    #[test]
    fn anything_a_shell_would_touch_is_quoted() {
        assert_eq!(sh(""), "''");
        assert_eq!(sh("/my dir/molf-hook"), "'/my dir/molf-hook'");
        assert_eq!(sh("it's"), "'it'\\''s'");
        assert_eq!(sh("$HOME/`x`"), "'$HOME/`x`'");
        assert_eq!(sh("a\"b"), "'a\"b'");
    }

    #[test]
    fn a_shell_reads_back_exactly_what_was_quoted() {
        for word in [
            "/my dir/it's here/molf-hook",
            "a\\b",
            "tab\there",
            "$(rm -rf x)",
            "*",
            "~",
            "-n",
            "new\nline",
        ] {
            let script = format!("printf %s {}", sh(word));
            let out = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(&script)
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), word, "through: {script}");
        }
    }

    #[test]
    fn toml_strings_escape_what_toml_reads() {
        assert_eq!(toml_basic("'/my dir/x' codex Stop"), "\"'/my dir/x' codex Stop\"");
        assert_eq!(toml_basic("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(toml_basic("bell\u{7}"), "\"bell\\u0007\"");
    }

    #[test]
    fn a_plain_path_is_absolute_and_asks_nothing_of_any_shell() {
        for path in ["/run/user/1000/molf/molf-hook", "/var/folders/x_y/T/molf.1/molf-hook", "/nix/store/a-b+c/bin"] {
            assert!(plain_path(path), "{path}");
        }
        for path in [
            "",
            "molf-hook",
            "~/molf-hook",
            "/my dir/molf-hook",
            "/it's/molf-hook",
            "/a\\b",
            "/a%b",
            "/a@b",
            "/a=b",
            "/a*b",
            "/a$b",
            "/a#b",
            "/a{b,c}",
            "/ü",
        ] {
            assert!(!plain_path(path), "{path}");
        }
    }
}
