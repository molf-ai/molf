//! A repository's setup of a new worktree (D316): `.flof/setup.sh` in its
//! main checkout, else `scripts.setup` of Orca's `orca.yaml` — the owner's
//! repositories already say it there. Not run here: the daemon writes one
//! script that runs it with the variables Orca gives its setup, and the
//! window runs that in the worktree's terminal, where the person sees it
//! and the agent starts only once it succeeded.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// The file of the main checkout that says how a worktree is set up.
pub const FLOF: &str = ".flof/setup.sh";
pub const ORCA: &str = "orca.yaml";

/// Which file says how a worktree of `main` is set up, and what its script
/// runs; `None` when no file does.
pub fn find(main: &Path) -> Option<(&'static str, String)> {
    let flof = main.join(FLOF);
    if flof.is_file() {
        // Its own file, as it is: from the main checkout, so a script not
        // committed yet runs too.
        return Some((FLOF, format!("exec bash {}\n", quote(&flof.to_string_lossy()))));
    }
    let orca = fs::read_to_string(main.join(ORCA)).ok()?;
    orca_setup(&orca).map(|script| (ORCA, script))
}

/// The script of `worktree`'s setup, written into its own git directory
/// (`git_dir`) — nothing to commit, nothing to clean up: `git worktree
/// remove` takes it along.
pub fn write(main: &Path, worktree: &Path, git_dir: &Path) -> Option<PathBuf> {
    let (from, body) = find(main)?;
    let (root, tree) = (main.to_string_lossy(), worktree.to_string_lossy());
    let name = worktree.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let script = format!(
        "# The setup of this worktree, written by flof from {from} (D316).\n\
         # It goes with the worktree.\n\
         export FLOF_ROOT_PATH={root}\n\
         export FLOF_WORKTREE_PATH={tree}\n\
         export ORCA_ROOT_PATH={root}\n\
         export ORCA_WORKTREE_PATH={tree}\n\
         export ORCA_WORKSPACE_NAME={name}\n\
         export CONDUCTOR_ROOT_PATH={root}\n\
         cd {tree} || exit 1\n\
         {body}",
        root = quote(&root),
        tree = quote(&tree),
        name = quote(&name),
    );
    let path = git_dir.join("flof-setup.sh");
    match fs::write(&path, script) {
        Ok(()) => Some(path),
        Err(error) => {
            tracing::warn!(path = %path.display(), "setup script not written: {error}");
            None
        }
    }
}

/// `text` in single quotes for a POSIX shell, a quote inside closed,
/// escaped and opened again.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `scripts.setup` of an `orca.yaml`, as Orca writes it: a literal block
/// (`setup: |`) or one line (`setup: pnpm install`). Not a YAML parser —
/// the one key, in the two forms Orca's documentation shows; anything else
/// is no setup rather than a wrong one.
fn orca_setup(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let indent = |line: &str| line.len() - line.trim_start().len();
    let blank = |line: &str| line.trim().is_empty() || line.trim_start().starts_with('#');
    let scripts = lines.iter().position(|line| indent(line) == 0 && key(line) == Some("scripts"))?;
    // The keys of `scripts` are as deep as its first one.
    let child = lines[scripts + 1..].iter().find(|line| !blank(line)).map(|line| indent(line)).filter(|n| *n > 0)?;
    for (at, line) in lines.iter().enumerate().skip(scripts + 1) {
        if blank(line) {
            continue;
        }
        if indent(line) < child {
            break;
        }
        if indent(line) != child || key(line) != Some("setup") {
            continue;
        }
        let value = line.split_once(':').map_or("", |(_, value)| value.trim());
        if !value.starts_with('|') && !value.starts_with('>') {
            let value = value.trim_matches(|c| c == '"' || c == '\'');
            return (!value.is_empty()).then(|| format!("{value}\n"));
        }
        let mut block: Vec<&str> = Vec::new();
        let mut depth = None;
        for next in &lines[at + 1..] {
            if next.trim().is_empty() {
                block.push("");
                continue;
            }
            if indent(next) <= child {
                break;
            }
            let depth = *depth.get_or_insert(indent(next));
            block.push(&next[depth.min(indent(next))..]);
        }
        while block.last() == Some(&"") {
            block.pop();
        }
        if block.is_empty() {
            return None;
        }
        // A folded block is one line; a literal one, a line per command.
        let joined = if value.starts_with('>') { block.join(" ") } else { block.join("\n") };
        return Some(format!("{joined}\n"));
    }
    None
}

/// The key of a `key: value` line.
fn key(line: &str) -> Option<&str> {
    let (key, _) = line.trim().split_once(':')?;
    Some(key.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orca_s_setup_block_is_read_as_it_is_written() {
        let orca = "scripts:\n  setup: |\n    node config/scripts/run-internal-dev-setup.mjs\n    pnpm install\n\n  archive: rm -rf x\nworktree:\n  sharedDirectories:\n    - node_modules\n";
        assert_eq!(orca_setup(orca).unwrap(), "node config/scripts/run-internal-dev-setup.mjs\npnpm install\n");
        assert_eq!(orca_setup("scripts:\n  setup: \"pnpm i\"\n").unwrap(), "pnpm i\n");
        assert_eq!(orca_setup("scripts:\n  run: pnpm dev\n"), None, "no setup");
        assert_eq!(orca_setup("other:\n  setup: no\n"), None, "not under scripts");
        assert_eq!(orca_setup("scripts:\n  nested:\n    setup: no\n"), None, "not a key of scripts");
        assert_eq!(orca_setup("scripts:\n  setup: |\n"), None, "an empty block");
    }

    #[test]
    fn a_quote_inside_a_path_survives_the_shell() {
        assert_eq!(quote("/home/u/it's"), r"'/home/u/it'\''s'");
    }

    #[test]
    fn the_script_sets_orca_s_variables_and_runs_in_the_worktree() {
        let temp = tempfile::tempdir().unwrap();
        let (main, tree, git_dir) = (temp.path().join("app"), temp.path().join("app-x"), temp.path().join("gd"));
        for dir in [&main, &tree, &git_dir] {
            fs::create_dir_all(dir).unwrap();
        }
        assert_eq!(write(&main, &tree, &git_dir), None, "nothing to set up");
        fs::write(main.join(ORCA), "scripts:\n  setup: |\n    touch made\n").unwrap();
        let script = write(&main, &tree, &git_dir).unwrap();
        let text = fs::read_to_string(&script).unwrap();
        assert!(text.contains(&format!("export ORCA_ROOT_PATH='{}'", main.display())), "{text}");
        assert!(text.ends_with("touch made\n"), "{text}");
        let ran = std::process::Command::new("bash").arg(&script).status().unwrap();
        assert!(ran.success() && tree.join("made").is_file(), "ran in the worktree");

        fs::create_dir_all(main.join(".flof")).unwrap();
        fs::write(main.join(FLOF), "echo \"$ORCA_WORKSPACE_NAME\" > from-flof\n").unwrap();
        let script = write(&main, &tree, &git_dir).unwrap();
        assert!(std::process::Command::new("bash").arg(&script).status().unwrap().success());
        assert_eq!(fs::read_to_string(tree.join("from-flof")).unwrap(), "app-x\n", ".flof/setup.sh wins");
    }
}
