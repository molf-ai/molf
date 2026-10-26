//! What moving a Claude Code session to another account takes besides
//! stopping it (D295): its conversation where the other account looks for
//! it, and the line typed at the session's shell that starts it again.
//!
//! Claude Code finds a conversation to resume under its configuration
//! directory, in `projects/<project>/<id>.jsonl`, the project named after
//! the folder it runs in. So the file is copied — not linked: the next move
//! back would otherwise copy a file onto itself through the link — into the
//! same project of the other directory, with the folder of the same id
//! beside it (its subagents and tool results), if there is one. Copied after
//! the run has stopped, so nothing it wrote last is left behind.

use std::{
    io,
    path::{Path, PathBuf},
};

/// Copies the conversation `transcript` — `<from>/projects/<p>/<id>.jsonl` —
/// into `<to>/projects/<p>/`, replacing what an earlier move left there.
/// Returns where it went. Into a temporary name first, then renamed: a
/// resumed run never reads half a file.
pub fn copy_conversation(transcript: &Path, to: &Path) -> io::Result<PathBuf> {
    let not_laid_out = || io::Error::new(io::ErrorKind::InvalidInput, "not <dir>/projects/<project>/<id>.jsonl");
    let name = transcript.file_name().ok_or_else(not_laid_out)?;
    let project = transcript.parent().and_then(Path::file_name).ok_or_else(not_laid_out)?;
    let into = to.join("projects").join(project);
    std::fs::create_dir_all(&into)?;
    let target = into.join(name);
    if super::same_dir(transcript, &target) {
        return Ok(target);
    }
    let partial = into.join(format!(".{}.molf-partial", name.to_string_lossy()));
    std::fs::copy(transcript, &partial)?;
    std::fs::rename(&partial, &target)?;
    // The conversation's own folder: subagents' transcripts, tool results.
    let folder = transcript.with_extension("");
    if folder.is_dir() {
        copy_tree(&folder, &into.join(folder.file_name().ok_or_else(not_laid_out)?))?;
    }
    Ok(target)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// How a shell is typed at: which assignments it reads in front of a
/// command, and how it quotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flavour {
    /// `sh`, `bash`, `zsh` and their kin: `NAME=value command`, `'…'`.
    Posix,
    /// `fish` takes `NAME=value command` since 3.1, and inside single
    /// quotes reads `\\` and `\'` as escapes.
    Fish,
    /// Anything else — `nu`, `elvish`, `pwsh` — reads `NAME=value` as a
    /// command of its own: `env` sets it instead, quoted the POSIX way.
    Other,
}

fn flavour(shell: &str) -> Flavour {
    match shell {
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "mksh" | "ash" | "yash" => Flavour::Posix,
        "fish" => Flavour::Fish,
        _ => Flavour::Other,
    }
}

/// A word every shell reads as itself.
fn plain(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with(['=', '~', '#'])
        && word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | ':' | ',' | '.' | '/' | '-' | '='))
}

fn quote(word: &str, flavour: Flavour) -> String {
    if plain(word) {
        return word.to_string();
    }
    match flavour {
        Flavour::Fish => format!("'{}'", word.replace('\\', "\\\\").replace('\'', "\\'")),
        Flavour::Posix | Flavour::Other => format!("'{}'", word.replace('\'', "'\\''")),
    }
}

/// The line typed at `shell` (its program's name) to start Claude Code
/// again on the account `dir` with `args`. The account goes in front, so
/// the person sees which one: `CLAUDE_CONFIG_DIR=<dir>`, or for the default
/// `MOLF_CLAUDE_ACCOUNT=` — the shim then clears a `CLAUDE_CONFIG_DIR` the
/// shell may have, since the default is no variable at all.
pub fn claude_line(shell: &str, dir: &Path, default: bool, args: &[String]) -> String {
    if default {
        command_line(shell, ("MOLF_CLAUDE_ACCOUNT", ""), "claude", args)
    } else {
        command_line(shell, ("CLAUDE_CONFIG_DIR", &dir.to_string_lossy()), "claude", args)
    }
}

/// The line typed at `shell` to run `program` with `args` and one variable
/// set for it — the account's, in front where the person sees it; an empty
/// value is set empty. A space first keeps the line out of a history that
/// ignores such lines (bash's `ignorespace`, zsh's `HIST_IGNORE_SPACE`,
/// fish always). What a move, a restore (D296) and a new account's login
/// (D372) type.
pub fn command_line(shell: &str, (name, value): (&str, &str), program: &str, args: &[String]) -> String {
    let flavour = flavour(shell);
    let mut line = String::from(" ");
    if flavour == Flavour::Other {
        line.push_str("env ");
    }
    line.push_str(name);
    line.push('=');
    if !value.is_empty() {
        line.push_str(&quote(value, flavour));
    }
    line.push(' ');
    line.push_str(program);
    for arg in args {
        line.push(' ');
        line.push_str(&quote(arg, flavour));
    }
    line
}

/// The line typed at `shell` to run `program` with `args` and nothing set
/// in front: what a terminal whose environment says it all types — Claude
/// Code on OpenRouter (D459), its account and its key in the shell's
/// environment and not on the screen. Quoted and led by a space as
/// [`command_line`] is.
pub fn plain_line(shell: &str, program: &str, args: &[String]) -> String {
    let flavour = flavour(shell);
    let mut line = format!(" {program}");
    for arg in args {
        line.push(' ');
        line.push_str(&quote(arg, flavour));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_conversation_and_its_folder_are_copied_into_the_same_project() {
        let home = tempfile::tempdir().unwrap();
        let from = home.path().join(".claude");
        let to = home.path().join(".claude-secondary");
        let transcript = from.join("projects/-home-u-src/abc.jsonl");
        write(&transcript, "{\"one\":1}\n");
        write(&from.join("projects/-home-u-src/abc/subagents/agent-1.jsonl"), "{}\n");
        // Another conversation of the project stays where it is.
        write(&from.join("projects/-home-u-src/other.jsonl"), "{}\n");

        let copied = copy_conversation(&transcript, &to).unwrap();
        assert_eq!(copied, to.join("projects/-home-u-src/abc.jsonl"));
        assert_eq!(std::fs::read_to_string(&copied).unwrap(), "{\"one\":1}\n");
        assert!(to.join("projects/-home-u-src/abc/subagents/agent-1.jsonl").is_file());
        assert!(!to.join("projects/-home-u-src/other.jsonl").exists());
        let names: Vec<_> = std::fs::read_dir(to.join("projects/-home-u-src")).unwrap().flatten().collect();
        assert_eq!(names.len(), 2, "no partial file left behind");

        // Back again, after the conversation grew there: the newer one wins.
        write(&copied, "{\"one\":1}\n{\"two\":2}\n");
        copy_conversation(&copied, &from).unwrap();
        assert_eq!(std::fs::read_to_string(&transcript).unwrap(), "{\"one\":1}\n{\"two\":2}\n");
        // Onto itself: nothing is truncated.
        copy_conversation(&transcript, &from).unwrap();
        assert_eq!(std::fs::read_to_string(&transcript).unwrap(), "{\"one\":1}\n{\"two\":2}\n");
    }

    #[test]
    fn a_missing_conversation_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        let gone = home.path().join(".claude/projects/p/gone.jsonl");
        assert!(copy_conversation(&gone, &home.path().join(".claude-x")).is_err());
    }

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn the_line_names_the_account_first_and_quotes_what_needs_it() {
        let resume = args(&["--resume", "abc-1", "--model", "opus", "--append-system-prompt", "be brief, it's late"]);
        assert_eq!(
            claude_line("zsh", Path::new("/home/u/.claude-secondary"), false, &resume),
            " CLAUDE_CONFIG_DIR=/home/u/.claude-secondary claude --resume abc-1 --model opus \
             --append-system-prompt 'be brief, it'\\''s late'"
        );
        assert_eq!(
            claude_line("bash", Path::new("/home/u/.claude"), true, &args(&["--resume", "abc-1"])),
            " MOLF_CLAUDE_ACCOUNT= claude --resume abc-1"
        );
        assert_eq!(
            claude_line("fish", Path::new("/home/my u/.claude-x"), false, &args(&["--system-prompt", "a\\b 'c'"])),
            " CLAUDE_CONFIG_DIR='/home/my u/.claude-x' claude --system-prompt 'a\\\\b \\'c\\''"
        );
        assert_eq!(
            claude_line("nu", Path::new("/h/.claude-x"), false, &args(&["--resume", "i"])),
            " env CLAUDE_CONFIG_DIR=/h/.claude-x claude --resume i"
        );
    }

    /// `/bin/sh` reads the line back as the words that were meant.
    #[cfg(unix)]
    #[test]
    fn a_posix_shell_reads_the_words_back() {
        let words =
            args(&["--resume", "abc", "--append-system-prompt", "it's \"$HOME\" `x` *", "--add-dir", "~", "=x"]);
        let line = claude_line("sh", Path::new("/my dir/.claude-x"), false, &words);
        let script = format!("claude() {{ printf '%s\\n' \"$CLAUDE_CONFIG_DIR\" \"$@\"; }}\n{line}");
        let out = std::process::Command::new("/bin/sh").arg("-c").arg(&script).output().unwrap();
        let mut expected = vec!["/my dir/.claude-x".to_string()];
        expected.extend(words);
        assert_eq!(String::from_utf8_lossy(&out.stdout).lines().collect::<Vec<_>>(), expected, "{line}");
    }
}
