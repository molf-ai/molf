//! The shim: a small `/bin/sh` script named like the CLI and standing first in
//! the pty's `PATH` (D17, DM11). It finds the real executable further down,
//! adds molf's hooks for this one run and `exec`s it, so the agent keeps the
//! shim's pid, its terminal and its exit status.
//!
//! A script rather than a binary because everything it does is `PATH`, `argv`
//! and `exec`, and a user who wonders what stands in front of their `claude`
//! can read it. The same template serves every adapter; an adapter only says
//! which words to add and when to stand aside.
//!
//! The address comes from the environment the daemon gave the pty
//! (`MOLF_SESSION`, `MOLF_INCARNATION`, `MOLF_SOCKET`), and so it is inherited
//! by whatever outlives the moment it was started in: an agent launched in a
//! tmux server that was first started from session 7 reports to session 7,
//! whichever terminal the tmux client is attached from.

use std::{io, path::Path};

use molf_platform::install;

#[cfg(unix)]
use crate::quote::sh;

pub(crate) struct Shim<'a> {
    /// The executable's name: the shim's file name and what it looks for.
    /// The Windows shim reads it from its own file name.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) name: &'a str,
    /// Words put in front of the user's own arguments when hooks are attached.
    pub(crate) inject: &'a [String],
    /// A file the injected words point at. If it is gone — a wiped runtime
    /// directory — the CLI would fail on it, so the shim runs it bare instead.
    pub(crate) needs_file: Option<&'a str>,
    /// Flags of the user's that the injected words would fight with, each
    /// matched as `flag` and `flag=…`. The user's wish wins: the shim adds
    /// nothing and the session falls back to presence.
    pub(crate) stand_aside: &'a [&'a str],
    /// The account a run starts on (D295, D370): the shim reads the file on
    /// every launch, so a run started after the window chose another
    /// account gets that one, whichever terminal it is typed in. Not on
    /// Windows yet: the Windows shim reads no such file.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) account: Option<ShimAccount<'a>>,
    /// flof's MCP server (D404), added while its file is there. Not on
    /// Windows yet: the Windows shim reads no such file.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) mcp: Option<Mcp<'a>>,
}

/// Where the chosen account is read, and the variables it goes into.
pub(crate) struct ShimAccount<'a> {
    /// `molf_agents::account_file`: the daemon's copy of the choice.
    pub(crate) file: &'a str,
    /// What the CLI reads: `CLAUDE_CONFIG_DIR`, `CODEX_HOME`.
    pub(crate) variable: &'static str,
    /// What the choice is handed on in: `MOLF_CLAUDE_ACCOUNT`.
    pub(crate) carrier: &'static str,
}

/// What the shim adds for flof's MCP server, and when (`crate::mcp`).
pub(crate) struct Mcp<'a> {
    /// The server is added only while this file is readable.
    pub(crate) file: &'a str,
    /// Put in front of the person's arguments — whether the hooks are
    /// attached or not: the server is no hook, and a person's `--settings`
    /// is no reason to go without it.
    pub(crate) words: &'a [String],
    /// The person's flags that say "only my servers", matched as
    /// `flag` and `flag=…`.
    pub(crate) stand_aside: &'a [&'a str],
}

#[cfg(unix)]
pub(crate) fn script(shim: &Shim) -> String {
    let name = sh(shim.name);
    let inject = shim.inject.iter().map(|word| sh(word)).collect::<Vec<_>>().join(" ");
    let needs_file = match shim.needs_file {
        Some(path) => format!("[ -r {} ] || attach=0\n", sh(path)),
        None => String::new(),
    };
    let stand_aside = if shim.stand_aside.is_empty() {
        String::new()
    } else {
        let patterns = shim.stand_aside.iter().map(|flag| format!("{0}|{0}=*", sh(flag))).collect::<Vec<_>>().join("|");
        // Everything after `--` is the user's text, not flags.
        format!("for arg do\n  case $arg in\n    --) break ;;\n    {patterns}) attach=0 ;;\n  esac\ndone\n")
    };
    let account = shim
        .account
        .as_ref()
        .map(|account| {
            // The variables are molf's own names, plain words: no quoting.
            fill(
                ACCOUNT,
                &[
                    ("FILE", &sh(account.file)),
                    ("PROJECTS", &sh(&format!("{}-projects.sh", account.file))),
                    ("VAR", account.variable),
                    ("CARRY", account.carrier),
                    ("NAME", &name),
                ],
            )
        })
        .unwrap_or_default();
    let mcp = shim.mcp.as_ref().map(mcp).unwrap_or_default();
    fill(
        TEMPLATE,
        &[
            ("NAME", &name),
            ("NEEDS_FILE", &needs_file),
            ("STAND_ASIDE", &stand_aside),
            ("ACCOUNT", &account),
            ("MCP", &mcp),
            ("INJECT", &inject),
        ],
    )
}

/// The block that adds flof's MCP server (D404). `set --` puts its words in
/// front of the person's, so both `exec` lines below carry them.
#[cfg(unix)]
fn mcp(mcp: &Mcp) -> String {
    let words = mcp.words.iter().map(|word| sh(word)).collect::<Vec<_>>().join(" ");
    let aside = if mcp.stand_aside.is_empty() {
        String::new()
    } else {
        let patterns = mcp.stand_aside.iter().map(|flag| format!("{0}|{0}=*", sh(flag))).collect::<Vec<_>>().join("|");
        format!("  for arg do\n    case $arg in\n      --) break ;;\n      {patterns}) mcp=0 ;;\n    esac\n  done\n")
    };
    fill(MCP, &[("FILE", &sh(mcp.file)), ("ASIDE", &aside), ("WORDS", &words)])
}

// Inside a molf terminal, while the daemon keeps the file: the integrations
// of this host as one MCP server, the person's own servers left as they are.
#[cfg(unix)]
const MCP: &str = r#"if [ -n "${MOLF_SOCKET-}" ] && [ -n "${MOLF_SESSION-}" ] && [ -r @{FILE} ]; then
  # flof's MCP server: the integrations connected in flof, as tools.
  mcp=1
@{ASIDE}  if [ "$mcp" = 1 ]; then
    set -- @{WORDS} "$@"
  fi
fi
"#;

// The account, in order of who decided it (D295, D370), with
// `MOLF_CLAUDE_ACCOUNT` and `CLAUDE_CONFIG_DIR` for Claude Code,
// `MOLF_CODEX_ACCOUNT` and `CODEX_HOME` for Codex: the carrier already set —
// by the shim of the agent this run is started from, or typed by the daemon
// moving a session, empty for the default — wins; then the CLI's own
// variable the person set themselves; then the daemon's closest folder
// choice for pwd -P, falling back to its default file (D452). A directory
// that is gone is the default, which for
// both CLIs is no variable at all. The choice is passed on in the carrier,
// so an agent's own `claude` or `codex` stays where its parent is. `read` is
// a builtin: no `cat` needed.
#[cfg(unix)]
const ACCOUNT: &str = r#"if [ -n "${MOLF_SOCKET-}" ] && [ -n "${MOLF_SESSION-}" ]; then
  # The account chosen in molf for @{NAME}, as @{VAR}.
  if [ -z "${@{CARRY}+set}" ]; then
    if [ -n "${@{VAR}-}" ]; then
      @{CARRY}=$@{VAR}
    else
      @{CARRY}=
      [ -r @{FILE} ] && IFS= read -r @{CARRY} < @{FILE}
      [ -r @{PROJECTS} ] && . @{PROJECTS}
      [ -d "$@{CARRY}" ] || @{CARRY}=
    fi
  fi
  if [ -n "$@{CARRY}" ]; then
    @{VAR}=$@{CARRY}
    export @{VAR}
  else
    unset @{VAR}
  fi
  export @{CARRY}
fi
"#;

/// The shim at `path`: the script on Unix. On Windows `molf-shim.exe` from
/// beside `hook_bin` — `molf-server` itself — copied under the CLI's name
/// (D270), and what it adds in a file beside the copy (`config`).
pub(crate) fn write(path: &Path, shim: &Shim, hook_bin: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let _ = hook_bin;
        install::write_if_changed(path, script(shim).as_bytes(), 0o755)
    }
    #[cfg(windows)]
    {
        let program = std::path::absolute(hook_bin)?.with_file_name(SHIM_BIN);
        if !program.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{SHIM_BIN} is not beside {}", hook_bin.display()),
            ));
        }
        install::write_if_changed(&config_path(path), config(shim).as_bytes(), 0o644)?;
        install::copy_if_changed(path, &program)
    }
}

/// Everything `write` put at `path`.
pub(crate) fn remove(path: &Path) -> io::Result<()> {
    install::remove_if_present(path)?;
    #[cfg(windows)]
    install::remove_if_present(&config_path(path))?;
    Ok(())
}

/// The Windows shim: a small program of its own beside `molf-server.exe`
/// (D270), copied under each CLI's name.
#[cfg(windows)]
const SHIM_BIN: &str = "molf-shim.exe";

/// Where the Windows shim beside `shim` reads what to add: `claude.exe` reads
/// `claude.shim`.
#[cfg(windows)]
fn config_path(shim: &Path) -> std::path::PathBuf {
    shim.with_extension("shim")
}

/// What the Windows shim (`molf-shim`, D270) adds to a launch: the script's
/// placeholders, as lines of a key, a tab and a value. Lines, not JSON: the
/// shim has nothing but `windows-sys` to read with, and nothing here can hold
/// a tab or a line break — Windows allows neither in a path, and the words are
/// molf's own.
#[cfg(any(windows, test))]
pub(crate) fn config(shim: &Shim) -> String {
    let mut out = String::from("molf-shim 1\n");
    for word in shim.inject {
        out.push_str(&format!("inject\t{word}\n"));
    }
    if let Some(path) = shim.needs_file {
        out.push_str(&format!("needs\t{path}\n"));
    }
    for flag in shim.stand_aside {
        out.push_str(&format!("aside\t{flag}\n"));
    }
    out
}

/// One pass over the template, so a path that happens to spell a placeholder
/// is copied as text and never expanded a second time.
#[cfg(unix)]
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + 256);
    let mut rest = template;
    while let Some(open) = rest.find("@{") {
        let (before, tail) = rest.split_at(open);
        let close = tail.find('}').expect("an unclosed placeholder in the shim template");
        let key = &tail[2..close];
        let value =
            values.iter().find(|(name, _)| *name == key).expect("an unknown placeholder in the shim template").1;
        out.push_str(before);
        out.push_str(value);
        rest = &tail[close + 1..];
    }
    out.push_str(rest);
    out
}

// Notes on the script, kept out of it so the generated file stays short:
//
// - `set -f`: an unquoted `$PATH` is split *and* globbed; a directory named
//   `*` must stay a name.
// - An empty `PATH` entry is skipped, although exec takes it for the current
//   folder. It is almost always `PATH=$PATH:$X` with `X` unset, and honouring
//   it would let whichever folder the terminal is in decide which CLI gets our
//   hooks. The daemon's own search (`find_real`) skips it the same way — and
//   a trailing one is dropped by the shell's splitting anyway.
// - `-ef` (same file) rather than comparing directory names: the shim
//   directory can appear in `PATH` twice, or through a symlink, and every one
//   of those is still this script.
// - `MOLF_SHIM_PID`/`MOLF_SHIM_CHOSE` break a loop with somebody else's shim.
//   Another wrapper further down `PATH` that also walks `PATH` skipping only
//   itself finds *us* first and execs us again, forever. An exec chain keeps
//   one pid, so meeting our own mark under our own pid means "you have been
//   here": the search resumes after the candidate chosen last time. A genuine
//   nested launch has another pid and searches from the top. The mark is
//   looked for before the shim skips itself: when the candidate chosen last
//   time is another molf's shim (a molf run inside a molf terminal), that
//   shim is the one reading the mark, and skipping itself first would pass
//   its own name without ever clearing it.
// - `MOLF_AGENT_OF` naming this very session — socket, session, incarnation
//   — means this CLI is being started by an agent that is itself running
//   here (or by the loop above). Its events would be indistinguishable from
//   the outer agent's, so it gets no hooks. A mark of any other session is
//   not ours to obey: it came down from a molf further out (a daemon started
//   in a molf terminal) or from the pty before this one, and a bare "set"
//   check once left every agent of such a daemon without hooks (D120). It
//   is the mark tmux gets wrong for nested servers and direnv right for
//   folders: say whose it is, and compare.
// - The run id is `<pid>-<seconds>`. The pid is the agent's own, because of
//   `exec`; the seconds make a recycled pid a different run. A late hook of an
//   old run carries the old id and the daemon drops it (DM15). The seconds come
//   from the shell where it has them (`/bin/sh` is often bash) and from `date`
//   otherwise — quietly, because a `PATH` without coreutils exists (found on
//   NixOS in the first test run) and a shim that prints is a shim in the way.
//   Without either the id is the pid alone, which is still a different run
//   unless the pid comes round again.
#[cfg(unix)]
const TEMPLATE: &str = r#"#!/bin/sh
# Generated by molf and rewritten whenever molf starts; edits do not survive.
#
# This stands first in PATH inside a molf terminal and runs the real program of
# the same name found further down. For that one run it adds molf's hooks on
# the command line, so molf can show whether the agent is working, waiting for
# you or done. None of your configuration files are read or changed, and
# outside molf this script changes nothing at all.
name=@{NAME}

resume_after=
[ "${MOLF_SHIM_PID-}" = "$$" ] && resume_after=${MOLF_SHIM_CHOSE-}
real=
set -f
old_ifs=$IFS
IFS=:
for dir in $PATH; do
  [ -n "$dir" ] || continue
  candidate=$dir/$name
  [ -f "$candidate" ] && [ -x "$candidate" ] || continue
  if [ -n "$resume_after" ]; then
    [ "$candidate" -ef "$resume_after" ] && resume_after=
    continue
  fi
  [ "$candidate" -ef "$0" ] && continue
  real=$candidate
  break
done
IFS=$old_ifs
set +f
if [ -z "$real" ]; then
  echo "$name: command not found" >&2
  exit 127
fi
MOLF_SHIM_PID=$$ MOLF_SHIM_CHOSE=$real
export MOLF_SHIM_PID MOLF_SHIM_CHOSE

attach=1
[ -n "${MOLF_SOCKET-}" ] && [ -n "${MOLF_SESSION-}" ] && [ -n "${MOLF_INCARNATION-}" ] || attach=0
here="${MOLF_SOCKET-} ${MOLF_SESSION-} ${MOLF_INCARNATION-}"
[ "${MOLF_AGENT_OF-}" != "$here" ] || attach=0
@{NEEDS_FILE}@{STAND_ASIDE}@{ACCOUNT}@{MCP}
if [ "$attach" = 1 ]; then
  stamp=${EPOCHSECONDS-}
  [ -n "$stamp" ] || stamp=$(date +%s 2>/dev/null)
  MOLF_AGENT_RUN=$$-$stamp MOLF_AGENT_OF=$here
  export MOLF_AGENT_RUN MOLF_AGENT_OF
  exec "$real" @{INJECT} "$@"
fi
exec "$real" "$@"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_shim_reads_lines() {
        let inject = vec!["--settings".to_string(), r"C:\Users\my name\molf\claude-hooks.json".to_string()];
        let text = config(&Shim {
            name: "claude",
            inject: &inject,
            needs_file: Some(r"C:\Users\my name\molf\claude-hooks.json"),
            stand_aside: &["--settings"],
            account: None,
            mcp: None,
        });
        assert_eq!(
            text,
            "molf-shim 1\ninject\t--settings\ninject\tC:\\Users\\my name\\molf\\claude-hooks.json\n\
             needs\tC:\\Users\\my name\\molf\\claude-hooks.json\naside\t--settings\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn injected_words_and_paths_are_shell_quoted() {
        let inject = vec!["--settings".to_string(), "/run/my dir/it's.json".to_string()];
        let text = script(&Shim {
            name: "claude",
            inject: &inject,
            needs_file: Some("/run/my dir/it's.json"),
            stand_aside: &["--settings"],
            account: None,
            mcp: None,
        });
        assert!(text.contains("exec \"$real\" --settings '/run/my dir/it'\\''s.json' \"$@\""), "{text}");
        assert!(text.contains("[ -r '/run/my dir/it'\\''s.json' ] || attach=0"), "{text}");
        assert!(text.contains("--settings|--settings=*) attach=0 ;;"), "{text}");
        assert!(!text.contains("@{"), "a placeholder was left in:\n{text}");
    }
}
