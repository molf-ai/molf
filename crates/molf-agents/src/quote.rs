//! The two quotings a hook command line passes through on its way to a CLI.
//!
//! Codex takes a hook as a *shell string* inside a *TOML value* given on the
//! command line by a *shell script* — three layers, each with its own rules,
//! and a path with a space or a quote has to survive all of them (DM15).
//! Claude Code needs neither: its exec form takes argv as a JSON array.

/// One word for a POSIX shell. Single quotes switch off every expansion, and
/// the only character they cannot hold is the single quote itself, which is
/// written as `'\''`: close, an escaped quote, open again. The same spelling is
/// read the same way by bash, zsh, dash and fish, which matters because Codex
/// runs hooks through the user's `$SHELL`, not through `/bin/sh`.
pub fn sh(word: &str) -> String {
    let plain = !word.is_empty()
        && word.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '%' | '+' | '=' | ':' | ',' | '.' | '/' | '-')
        });
    if plain {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// A TOML basic string. Literal strings (`'…'`) would be simpler but cannot
/// hold a single quote, and a shell-quoted command is made of them.
pub fn toml_basic(text: &str) -> String {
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
}
