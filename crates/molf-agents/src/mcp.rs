//! flof's MCP server in an agent's run (D404): the integrations a host is
//! connected to, as tools the agent may call — `molf-server mcp`, which asks
//! the daemon, so the token stays there.
//!
//! **The switch is a file.** The daemon keeps [`mcp_file`] in the runtime
//! directory exactly while an integration is connected and
//! `integrations.agents` allows it; the shim looks for it on every launch,
//! as Claude's shim reads the account (D295). So a connection made after a
//! terminal opened reaches the next `claude` typed in it, and a host with
//! nothing connected starts its agents with no server they would find
//! empty. The file holds no secret.
//!
//! **Claude Code** gets `--mcp-config=<file>`, the file being Claude Code's
//! own JSON. Servers given that way are added to the person's own — user,
//! project and plugin servers stay — unless they pass
//! `--strict-mcp-config`, which says only theirs: then the shim adds
//! nothing. The `=` matters: `--mcp-config` takes any number of values, and
//! with a space a prompt after it would be read as one more file. Checked
//! in the commander inside Claude Code 2.1.274: only `--mcp-config <x>`
//! arms the many-values reading; `--mcp-config=<x>` is one value.
//!
//! **Codex** has no file to point at; its servers come from
//! `mcp_servers.<name>` in its configuration, and `-c` lays a value over it
//! for one run, as its hooks do (see `codex`). Three keys: the command, its
//! arguments, and `default_tools_approval_mode = "prompt"` — publishing
//! makes something public, and Codex would otherwise call the tool on its
//! own. Codex starts a server with a cleared environment (a short list of
//! variables — `HOME`, `PATH`, `TMPDIR` and their kin, checked at
//! `rust-v0.163.0`), so where the daemon is goes in the arguments, never in
//! a variable.

use std::{
    io,
    path::{Path, PathBuf},
};

use serde_json::json;

use crate::{adapter::utf8, quote::toml_basic};

/// The server's name in an agent's list: `mcp__flof__paste_publish` in
/// Claude Code. Not `pastedev`, which a person who installed the service's
/// own CLI may have already.
pub const SERVER: &str = "flof";

/// The file whose presence gives agents the server, and which Claude Code
/// reads it from.
pub fn mcp_file(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("mcp.json")
}

/// The link to `molf-server` the server is started by: `install` puts it
/// beside `molf-hook`, for the same reason — what the agent is given names
/// a path that stays when an update moves the binary, so the shim and the
/// file are not rewritten under a running agent for it. Not the `molf-hook`
/// link itself: under that name the binary is the hook.
pub fn server_link(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(format!("molf-server{}", std::env::consts::EXE_SUFFIX))
}

/// How an agent starts the server: `molf-server mcp` of this build, told
/// where the daemon's socket is.
pub struct Launch {
    pub command: String,
    pub args: Vec<String>,
}

impl Launch {
    pub fn new(runtime_dir: &Path) -> io::Result<Launch> {
        let command = utf8(&server_link(runtime_dir))?.to_string();
        let runtime = utf8(runtime_dir)?.to_string();
        Ok(Launch { command, args: vec!["mcp".into(), "--runtime-dir".into(), runtime] })
    }

    /// Claude Code's `--mcp-config` file: its own format, one stdio server.
    pub fn claude_config(&self) -> String {
        let config = json!({
            "mcpServers": {
                SERVER: { "type": "stdio", "command": self.command, "args": self.args }
            }
        });
        serde_json::to_string_pretty(&config).expect("plain JSON")
    }

    /// Codex's `-c` pairs, in TOML as its parser reads them.
    pub(crate) fn codex_words(&self) -> Vec<String> {
        let args = self.args.iter().map(|arg| toml_basic(arg)).collect::<Vec<_>>().join(",");
        [
            format!("mcp_servers.{SERVER}.command={}", toml_basic(&self.command)),
            format!("mcp_servers.{SERVER}.args=[{args}]"),
            format!("mcp_servers.{SERVER}.default_tools_approval_mode=\"prompt\""),
        ]
        .into_iter()
        .flat_map(|value| ["-c".to_string(), value])
        .collect()
    }
}

/// Agents of this host get the server from their next launch on: the file
/// written.
pub fn enable(runtime_dir: &Path) -> io::Result<()> {
    let launch = Launch::new(runtime_dir)?;
    molf_platform::install::write_if_changed(&mcp_file(runtime_dir), launch.claude_config().as_bytes(), 0o644)
}

/// … and from their next launch on, not. Runs already started keep theirs:
/// it is in their argv, and finds nothing to offer once the daemon has no
/// integration.
pub fn disable(runtime_dir: &Path) -> io::Result<()> {
    molf_platform::install::remove_if_present(&mcp_file(runtime_dir))
}

/// What the shim adds to a launch while the file is there.
pub(crate) struct Words {
    pub(crate) words: Vec<String>,
    /// The person's flags that say "no servers but mine".
    pub(crate) stand_aside: &'static [&'static str],
}

pub(crate) fn claude_words(runtime_dir: &Path) -> io::Result<Words> {
    let file = mcp_file(runtime_dir);
    Ok(Words { words: vec![format!("--mcp-config={}", utf8(&file)?)], stand_aside: &["--strict-mcp-config"] })
}

pub(crate) fn codex_words(runtime_dir: &Path) -> io::Result<Words> {
    Ok(Words { words: Launch::new(runtime_dir)?.codex_words(), stand_aside: &[] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn claude_gets_one_word_and_its_own_json() {
        let words = claude_words(Path::new("/run/user/1000/molf")).unwrap();
        assert_eq!(words.words, ["--mcp-config=/run/user/1000/molf/mcp.json"]);
        assert_eq!(words.stand_aside, ["--strict-mcp-config"]);
        let launch = Launch::new(Path::new("/run/my dir/molf")).unwrap();
        let config: serde_json::Value = serde_json::from_str(&launch.claude_config()).unwrap();
        let server = &config["mcpServers"]["flof"];
        assert_eq!(server["type"], "stdio");
        assert_eq!(server["command"], "/run/my dir/molf/molf-server");
        assert_eq!(server["args"], json!(["mcp", "--runtime-dir", "/run/my dir/molf"]));
    }

    #[cfg(unix)]
    #[test]
    fn codex_gets_three_overrides_in_toml() {
        let words = codex_words(Path::new("/run/it's \"x\"")).unwrap().words;
        assert_eq!(words.len(), 6);
        assert!(words.iter().step_by(2).all(|word| word == "-c"));
        assert_eq!(words[1], r#"mcp_servers.flof.command="/run/it's \"x\"/molf-server""#);
        assert_eq!(words[3], r#"mcp_servers.flof.args=["mcp","--runtime-dir","/run/it's \"x\""]"#);
        assert_eq!(words[5], r#"mcp_servers.flof.default_tools_approval_mode="prompt""#);
    }

    #[test]
    fn the_file_comes_and_goes() {
        let dir = tempfile::tempdir().unwrap();
        enable(dir.path()).unwrap();
        let written = std::fs::read_to_string(mcp_file(dir.path())).unwrap();
        assert!(written.contains("\"mcpServers\""), "{written}");
        disable(dir.path()).unwrap();
        assert!(!mcp_file(dir.path()).exists());
        disable(dir.path()).unwrap();
    }
}
