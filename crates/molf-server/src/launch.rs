//! How a session's process is started: which shell, in what environment, with
//! which integration (DM11, T16, T17).
//!
//! Shell integration is injected through the pty's environment and never by
//! editing a file of the person's. The scripts are ordinary files in this
//! crate, compiled into the binary and written into the runtime directory when
//! the daemon starts. Foreign integration already in the environment (kitty,
//! VS Code) is left alone: what we fix is how we read other people's input,
//! not other people's environment.

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Mutex,
};

use molf_platform::Dirs;
use molf_proto::{DESKTOP_VARS, SessionId};
use molf_session::Launch;

use molf_settings::{
    DaemonSettings,
    daemon::{OptionAsAlt, OptionSide},
};

/// One process of one session, as the hub asks for it: everything
/// [`Launcher::launch`] needs that is not the daemon's settings.
pub struct Start {
    pub session: SessionId,
    pub incarnation: u32,
    pub cwd: PathBuf,
    /// `None` is the shell: the setting's, else the login shell.
    pub program: Option<String>,
    pub args: Vec<String>,
    pub cols: u16,
    pub rows: u16,
    /// The colours the program is told of (T11).
    pub theme: Option<molf_proto::Theme>,
}

const ZSHENV: &str = include_str!("../shell/zshenv");
const ZSH: &str = include_str!("../shell/molf.zsh");
const BASHRC: &str = include_str!("../shell/bashrc");
const FISH: &str = include_str!("../shell/molf.fish");

pub struct Launcher {
    shell_dir: PathBuf,
    shim_dir: PathBuf,
    hooks_socket: PathBuf,
    ssh_agent_link: PathBuf,
    installed: bool,
    /// Where the desktop is, as this machine's window last said (D208);
    /// `None` until a window has.
    desktop: Mutex<Option<Vec<(String, String)>>>,
}

impl Launcher {
    /// Writes the integration scripts. A failure is not fatal: sessions then
    /// start without integration and their folder comes from polling (T18).
    pub fn install(dirs: &Dirs) -> Self {
        let shell_dir = dirs.shell_dir();
        let installed =
            write_scripts(&shell_dir).map_err(|e| tracing::warn!("shell integration not installed: {e}")).is_ok();
        Self {
            shell_dir,
            shim_dir: dirs.shim_dir(),
            hooks_socket: dirs.hooks_socket(),
            ssh_agent_link: dirs.ssh_agent_link(),
            installed,
            desktop: Mutex::new(None),
        }
    }

    /// A window of this machine said where its desktop is: what new
    /// sessions get from now on. Sessions already running keep theirs, as
    /// panes do under tmux.
    pub fn set_desktop(&self, desktop: Vec<(String, String)>) {
        let desktop = desktop.into_iter().filter(|(name, _)| DESKTOP_VARS.contains(&name.as_str())).collect();
        *self.desktop.lock().unwrap() = Some(desktop);
    }

    pub fn launch(&self, config: &DaemonSettings, start: Start) -> Launch {
        let Start { session, incarnation, cwd, program, args, cols, rows, theme } = start;
        let mut launch = Launch::shell(cwd);
        let is_shell = program.is_none();
        launch.program = program
            .or_else(|| config.terminal.shell.as_ref().map(|shell| shell.as_str().to_string()))
            .unwrap_or_else(molf_session::login_shell);
        launch.args = args;
        launch.cols = cols;
        launch.rows = rows;
        launch.scrollback = config.terminal.scrollback as usize;
        launch.option_as_alt = option_as_alt(config.terminal.option_as_alt);
        if let Some(theme) = theme {
            launch.colors = Some((crate::convert::to_rgb(theme.fg), crate::convert::to_rgb(theme.bg)));
            launch.palette = Some(theme.ansi.map(crate::convert::to_rgb));
        }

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
        let path = if config.agents.track { format!("{}:{path}", self.shim_dir.display()) } else { path };
        env.push(("PATH".to_string(), path));
        // The desktop of the window that spoke last; one it did not name is
        // taken out, or a session would be told of the window before it.
        let desktop = self.desktop.lock().unwrap().clone();
        if let Some(desktop) = &desktop {
            env.extend(desktop.iter().cloned());
        }
        // The agent: the desk's, when this machine's window has one (D215);
        // otherwise the newest ssh connection's, through a link the proxy
        // moves (tmux's `update-environment`). The login shell's never
        // counts: the daemon drops `SSH_*` from it.
        let desk_agent = desktop.iter().flatten().any(|(name, _)| name == "SSH_AUTH_SOCK");
        if !desk_agent && self.ssh_agent_link.symlink_metadata().is_ok() {
            env.push(("SSH_AUTH_SOCK".to_string(), self.ssh_agent_link.to_string_lossy().into_owned()));
        }
        if desktop.is_some() {
            launch.unset = DESKTOP_VARS
                .iter()
                .filter(|name| !env.iter().any(|(n, _)| n == *name))
                .map(|n| n.to_string())
                .collect();
        }

        if is_shell && config.terminal.shell_integration && self.installed {
            self.integrate(&mut launch, &mut env);
        }
        launch.env = env;
        launch
    }

    fn integrate(&self, launch: &mut Launch, env: &mut Vec<(String, String)>) {
        let shell = Path::new(&launch.program).file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        let dir = self.shell_dir.to_string_lossy().into_owned();
        match shell.as_str() {
            "zsh" => {
                if let Ok(original) = std::env::var("ZDOTDIR") {
                    env.push(("MOLF_ORIG_ZDOTDIR".into(), original));
                }
                env.push(("ZDOTDIR".into(), format!("{dir}/zsh")));
                env.push(("MOLF_SHELL_DIR".into(), dir));
            }
            "bash" => {
                launch.args = vec!["--rcfile".into(), format!("{dir}/bashrc"), "-i".into()];
                env.push(("MOLF_SHELL_DIR".into(), dir));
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

/// daemon.json's spelling of Option-as-Alt (T4) in the engine's terms.
fn option_as_alt(setting: OptionAsAlt) -> molf_session::OptionAsAlt {
    match setting {
        OptionAsAlt::Both(false) => molf_session::OptionAsAlt::False,
        OptionAsAlt::Both(true) => molf_session::OptionAsAlt::True,
        OptionAsAlt::Side(OptionSide::Left) => molf_session::OptionAsAlt::Left,
        OptionAsAlt::Side(OptionSide::Right) => molf_session::OptionAsAlt::Right,
    }
}
