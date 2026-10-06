//! How a session's process is started: which shell, in what environment, with
//! which integration (DM11, T16, T17).
//!
//! Shell integration is injected through the pty's environment and never by
//! editing a file of the person's. The scripts are ordinary files in this
//! crate, compiled into the binary and written into the runtime directory when
//! the daemon starts. Foreign integration already in the environment (kitty,
//! VS Code) is left alone: what we fix is how we read other people's input,
//! not other people's environment. An agent run's markers are not
//! integration: they name a process the daemon outlives (D163).

use std::{
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

use molf_platform::Dirs;
use molf_proto::SessionId;
use molf_session::Launch;

use crate::config::Config;

const ZSHENV: &str = include_str!("../shell/zshenv");
const ZSH: &str = include_str!("../shell/molf.zsh");
const BASHRC: &str = include_str!("../shell/bashrc");
const FISH: &str = include_str!("../shell/molf.fish");

pub struct Launcher {
    shell_dir: PathBuf,
    shim_dir: PathBuf,
    hooks_socket: PathBuf,
    holders_dir: PathBuf,
    legacy_holders: Option<PathBuf>,
    chat_socket: PathBuf,
    installed: bool,
}

pub struct Holding {
    pub id: u64,
    pub incarnation: u32,
    pub socket: PathBuf,
}

impl Launcher {
    /// Writes the integration scripts. A failure is not fatal: sessions then
    /// start without integration and their folder comes from polling (T18).
    pub fn install(dirs: &Dirs) -> Self {
        let shell_dir = dirs.shell_dir();
        let installed =
            write_scripts(&shell_dir).map_err(|e| tracing::warn!("shell integration not installed: {e}")).is_ok();
        let holders_dir = dirs.holders_dir();
        if let Err(error) = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&holders_dir) {
            tracing::warn!("no folder for holders: {error}");
        }
        let legacy_holders = dirs.legacy_runtime.as_ref().map(|legacy| legacy.join("h"));
        Self {
            shell_dir,
            shim_dir: dirs.shim_dir(),
            hooks_socket: dirs.hooks_socket(),
            holders_dir,
            legacy_holders,
            chat_socket: dirs.chat_socket(),
            installed,
        }
    }

    pub fn holdings(&self) -> Vec<Holding> {
        let old = self
            .legacy_holders
            .as_ref()
            .filter(|dir| std::fs::canonicalize(dir).ok() != std::fs::canonicalize(&self.holders_dir).ok());
        [Some(&self.holders_dir), old]
            .into_iter()
            .flatten()
            .filter_map(|dir| std::fs::read_dir(dir).ok())
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let (id, incarnation) = name.strip_suffix(".sock")?.split_once('-')?;
                Some(Holding { id: id.parse().ok()?, incarnation: incarnation.parse().ok()?, socket: entry.path() })
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn launch(
        &self,
        config: &Config,
        session: SessionId,
        incarnation: u32,
        cwd: PathBuf,
        program: Option<String>,
        args: Vec<String>,
        cols: u16,
        rows: u16,
        colors: Option<(u32, u32)>,
        palette: Option<[molf_session::Rgb; 16]>,
    ) -> Launch {
        let mut launch = Launch::shell(cwd);
        let is_shell = program.is_none();
        launch.login = cfg!(target_os = "macos") && is_shell && config.shell.is_none();
        launch.program = program.or_else(|| config.shell.clone()).unwrap_or_else(molf_session::login_shell);
        launch.args = args;
        launch.cols = cols;
        launch.rows = rows;
        launch.scrollback = config.scrollback as usize;
        launch.option_as_alt = config.option_as_alt;
        launch.colors = colors.map(|(fg, bg)| (crate::convert::to_rgb(fg), crate::convert::to_rgb(bg)));
        launch.palette = palette;
        launch.socket = self.holders_dir.join(format!("{}-{incarnation}.sock", session.0));
        launch.incarnation = incarnation;

        // The environment is the daemon's own plus what identifies this
        // session to a hook (DM11). A client's PATH or env is never mixed in.
        let mut env = vec![
            ("MOLF_SESSION".to_string(), session.0.to_string()),
            ("MOLF_INCARNATION".to_string(), incarnation.to_string()),
            ("MOLF_SOCKET".to_string(), self.hooks_socket.to_string_lossy().into_owned()),
        ];
        // Without the shims first on the PATH an agent is an ordinary
        // program: no hooks, no state, no names (`agents.track`).
        let path = std::env::var("PATH").unwrap_or_default();
        let path = if config.track_agents { format!("{}:{path}", self.shim_dir.display()) } else { path };
        env.push(("PATH".to_string(), path));
        // What Claude Code's plugin looks for; without it the plugin stays
        // silent and the tab has no chat view (`agents.chat`, D200).
        if config.track_agents && config.chat {
            env.push(("MOLF_CHAT_SOCKET".to_string(), self.chat_socket.to_string_lossy().into_owned()));
        }

        if is_shell && config.shell_integration && self.ensure_scripts() {
            self.integrate(&mut launch, &mut env);
        }
        launch.env = env;
        launch.unset = molf_agents::Agent::ALL.into_iter().flat_map(inherited_from_run).map(str::to_string).collect();
        launch
    }

    /// Written again if anything took them since the daemon started: a shell
    /// pointed at an integration that is not there starts without the
    /// person's own configuration.
    fn ensure_scripts(&self) -> bool {
        self.installed && write_scripts(&self.shell_dir).map_err(|e| tracing::warn!("shell integration: {e}")).is_ok()
    }

    fn integrate(&self, launch: &mut Launch, env: &mut Vec<(String, String)>) {
        let shell = Path::new(&launch.program).file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        let dir = self.shell_dir.to_string_lossy().into_owned();
        let shims = self.shim_dir.to_string_lossy().into_owned();
        match shell.as_str() {
            "zsh" => {
                if let Ok(original) = std::env::var("ZDOTDIR") {
                    env.push(("MOLF_ORIG_ZDOTDIR".into(), original));
                }
                env.push(("ZDOTDIR".into(), format!("{dir}/zsh")));
                env.push(("MOLF_SHELL_DIR".into(), dir));
                env.push(("MOLF_SHIM_DIR".into(), shims));
            }
            "bash" => {
                launch.args = vec!["--rcfile".into(), format!("{dir}/bashrc"), "-i".into()];
                if std::mem::take(&mut launch.login) {
                    env.push(("MOLF_BASH_LOGIN".into(), "1".into()));
                }
                env.push(("MOLF_SHELL_DIR".into(), dir));
                env.push(("MOLF_SHIM_DIR".into(), shims));
            }
            "fish" => {
                let original = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
                // An unset XDG_DATA_DIRS means these two; naming only ours
                // would hide the system's own vendor configuration from fish.
                let rest =
                    if original.is_empty() { "/usr/local/share:/usr/share".to_string() } else { original.clone() };
                env.push(("MOLF_ORIG_XDG_DATA_DIRS".into(), original));
                env.push(("XDG_DATA_DIRS".into(), format!("{dir}/fish-data:{rest}")));
                env.push(("MOLF_SHELL_DIR".into(), dir));
                env.push(("MOLF_SHIM_DIR".into(), shims));
            }
            // Any other shell runs clean; its folder comes from polling.
            _ => {}
        }
    }
}

fn write_scripts(dir: &Path) -> std::io::Result<()> {
    let files: [(&str, &str); 4] = [
        ("zsh/.zshenv", ZSHENV),
        ("molf.zsh", ZSH),
        ("bashrc", BASHRC),
        ("fish-data/fish/vendor_conf.d/molf.fish", FISH),
    ];
    for (name, content) in files {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Rewritten only when it differs: a running shell may be reading it.
        if std::fs::read_to_string(&path).ok().as_deref() != Some(content) {
            std::fs::write(&path, content)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
        }
    }
    Ok(())
}

/// What the daemon carries from an agent run that started it: the run's
/// markers always, and its choices (the account among them) when a marker
/// shows the daemon was started inside that run.
fn inherited_from_run(agent: molf_agents::Agent) -> Vec<&'static str> {
    let markers = agent.run_markers();
    let started_inside = markers.iter().any(|name| std::env::var_os(name).is_some());
    let choices = if started_inside { agent.run_choices() } else { &[] };
    markers.iter().chain(choices).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integration_taken_away_is_written_again() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r"));
        let launcher = Launcher::install(&dirs);
        let zshenv = dirs.shell_dir().join("zsh/.zshenv");
        std::fs::remove_file(&zshenv).unwrap();
        assert!(launcher.ensure_scripts());
        assert_eq!(std::fs::read_to_string(&zshenv).unwrap(), ZSHENV);
    }
}
