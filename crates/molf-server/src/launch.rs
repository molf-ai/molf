//! How a session's process is started: which shell, in what environment, with
//! which integration (DM9, T13).
//!
//! Shell integration is injected through the pty's environment and never by
//! editing a file of the person's. The scripts are ordinary files in this
//! crate, compiled into the binary and written into the support directory
//! (`Dirs::support`) when the daemon starts, and again before any shell that
//! would find one missing. Foreign integration already in the environment (kitty,
//! VS Code) is left alone: what we fix is how we read other people's input,
//! not other people's environment.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use molf_platform::Dirs;
use molf_proto::DESKTOP_VARS;
use molf_session::Launch;

use molf_settings::{
    DaemonSettings,
    daemon::{OptionAsAlt, OptionSide},
};

use crate::desktop::DesktopSource;

/// One process of one session, as the hub asks for it: everything
/// [`Launcher::launch`] needs that is not the daemon's settings.
pub struct Start {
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
const POWERSHELL: &str = include_str!("../shell/molf.ps1");

/// `cmd.exe`'s integration is its prompt (`PROMPT`, the recipe Windows
/// Terminal gives): `$e` an escape, `$P` the folder. The folder and the
/// prompt's start are told; an exit code `cmd` does not give.
const CMD_PROMPT: &str = "$e]9;9;$P$e\\$e]133;A$e\\";

/// Where the desktop is, as variables for a session's environment; `None`
/// when no desktop is known (D321).
pub type Desktop = Option<Vec<(String, String)>>;

pub struct Launcher {
    shell_dir: PathBuf,
    /// Where every session's holder goes and what it is.
    hold: molf_session::HoldPlace,
    ssh_agent_link: PathBuf,
    /// One writer of the scripts at a time: two shells starting together
    /// would share the temporary file `write_if_changed` names by pid.
    writing: Mutex<()>,
    /// Where the desktop is, as this machine's windows said (D208).
    windows: Mutex<Windows>,
    /// Where it is when no window is there to say: the user's service
    /// manager (D321).
    manager: Box<dyn DesktopSource>,
}

/// What this machine's windows said of their desktop.
#[derive(Default)]
struct Windows {
    /// Each connected window's, by client, oldest first.
    connected: Vec<(u64, Vec<(String, String)>)>,
    /// The last one said, kept after its window left.
    last: Option<Vec<(String, String)>>,
}

impl Launcher {
    /// Writes the integration scripts. A failure is not fatal: sessions then
    /// start without integration and their folder comes from polling (T14).
    /// `holder` is the `molf-hold` sessions start under: the one beside the
    /// daemon's program (`molf_hold::beside`), or a test's. `manager` says
    /// where the desktop is when no window is there to.
    pub fn install(dirs: &Dirs, holder: PathBuf, manager: Box<dyn DesktopSource>) -> Self {
        let launcher = Self {
            shell_dir: dirs.shell_dir(),
            hold: hold_place(dirs, holder),
            ssh_agent_link: dirs.ssh_agent_link(),
            writing: Mutex::new(()),
            windows: Mutex::default(),
            manager,
        };
        launcher.scripts_ready();
        launcher
    }

    /// The scripts are on disk as this build wrote them — written again if
    /// anything took them. Asked before every shell, as VS Code and Orca do:
    /// the directory is the daemon's, but a cleaner or a hand may empty it,
    /// and a zsh sent to a `ZDOTDIR` without its `.zshenv` silently reads
    /// none of the person's files. Four small reads per shell; when even a
    /// write fails, the shell starts without integration rather than broken.
    fn scripts_ready(&self) -> bool {
        let _writing = self.writing.lock().unwrap();
        write_scripts(&self.shell_dir).map_err(|e| tracing::warn!("shell integration not installed: {e}")).is_ok()
    }

    /// `client`, a window of this machine, said where its desktop is: what
    /// new sessions get while it is connected. Sessions already running
    /// keep theirs, as panes do under tmux.
    pub fn set_desktop(&self, client: u64, desktop: Vec<(String, String)>) {
        let desktop: Vec<(String, String)> =
            desktop.into_iter().filter(|(name, _)| DESKTOP_VARS.contains(&name.as_str())).collect();
        let mut windows = self.windows.lock().unwrap();
        windows.connected.retain(|(said, _)| *said != client);
        windows.connected.push((client, desktop.clone()));
        windows.last = Some(desktop);
    }

    /// `client` is gone; whatever it said of its desktop no longer vouches
    /// for it.
    pub fn client_gone(&self, client: u64) {
        self.windows.lock().unwrap().connected.retain(|(said, _)| *said != client);
    }

    /// Where whatever the daemon starts for the desktop draws (D321, D322):
    /// the desktop of the newest window of this machine that is connected —
    /// it knows most, the cursor and the desk's agent among it, and while it
    /// draws its desktop is alive; else the service manager's, which the
    /// compositor keeps up to date and empties when it ends; else what the
    /// last window said, which may be stale but is all there is. One place
    /// for the sessions and for the window the tray opens.
    pub fn desktop(&self) -> Desktop {
        let (connected, last) = {
            let windows = self.windows.lock().unwrap();
            (windows.connected.last().map(|(_, desktop)| desktop.clone()), windows.last.clone())
        };
        // The manager is asked with no lock held: it is a round trip.
        connected.or_else(|| self.manager.desktop()).or(last)
    }

    /// A session's process as it is started: [`Launcher::shape`] and the
    /// environment.
    pub fn launch(&self, config: &DaemonSettings, start: Start) -> Launch {
        self.launch_on(config, start, self.desktop())
    }

    /// [`launch`](Self::launch) with `desktop` already asked: several
    /// sessions started together ask once (`Hub::restore_sessions`).
    pub fn launch_on(&self, config: &DaemonSettings, start: Start, desktop: Desktop) -> Launch {
        let is_shell = start.program.is_none();
        let mut launch = self.shape(config, start);

        // The environment is the daemon's own (DM9); a client's PATH or env
        // is never mixed in. The PATH is the session's own: on Windows the
        // registry's of this moment (D266), elsewhere the daemon's.
        let mut env = vec![("PATH".to_string(), session_path().to_string_lossy().into_owned())];
        // Where the desktop is (D321); one the source did not name is taken
        // out, or a session would be told of the window before it.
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

        if is_shell && config.terminal.shell_integration && self.scripts_ready() {
            self.integrate(&mut launch, &mut env);
        }
        launch.env = env;
        launch
    }

    /// The process without its environment: what a session whose program
    /// already runs under its holder is taken over with (DM17). Its
    /// environment was given when it started, and asking where the desktop
    /// is for each of them would ask the session manager once per session
    /// while the daemon restarts.
    pub fn shape(&self, config: &DaemonSettings, start: Start) -> Launch {
        let Start { cwd, program, args, cols, rows, theme } = start;
        let mut launch = Launch::shell(cwd, self.hold.clone());
        launch.program = program
            .or_else(|| config.terminal.shell.as_ref().map(|shell| shell.as_str().to_string()))
            .unwrap_or_else(molf_session::login_shell);
        launch.args = args;
        launch.cols = cols;
        launch.rows = rows;
        launch.scrollback = config.terminal.scrollback as usize;
        launch.image_storage = config.terminal.images.storage_bytes();
        launch.option_as_alt = option_as_alt(config.terminal.option_as_alt);
        launch.hold = self.hold.clone();
        if let Some(theme) = theme {
            launch.colors = Some((crate::convert::to_rgb(theme.fg), crate::convert::to_rgb(theme.bg)));
            launch.palette = Some(theme.ansi.map(crate::convert::to_rgb));
        }
        launch
    }

    fn integrate(&self, launch: &mut Launch, env: &mut Vec<(String, String)>) {
        // By the name without its extension, and on Windows without regard
        // to case: `pwsh.exe`, `bash.exe`.
        let shell =
            Path::new(&launch.program).file_stem().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
        let dir = self.shell_dir.to_string_lossy().into_owned();
        match shell.as_str() {
            "zsh" => {
                if let Ok(original) = std::env::var("ZDOTDIR") {
                    env.push(("MOLF_ORIG_ZDOTDIR".into(), original));
                }
                env.push(("ZDOTDIR".into(), format!("{dir}/zsh")));
                env.push(("MOLF_SHELL_DIR".into(), dir));
            }
            // Git Bash too: its `$PWD` (`/c/Users/…`) reads back as a
            // Windows folder (molf-session, `pwd`).
            "bash" => {
                let rc = self.shell_dir.join("bashrc").to_string_lossy().into_owned();
                launch.args = vec!["--rcfile".into(), rc, "-i".into()];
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
            // As VS Code does it: the script's text as the command, after the
            // profile. Not `-EncodedCommand`, which antivirus programs block.
            "pwsh" | "powershell" if launch.args.is_empty() => {
                launch.args = vec!["-NoExit".into(), "-Command".into(), POWERSHELL.into()];
            }
            // Before the person's own prompt, if the registry has one.
            "cmd" => {
                let own = molf_session::base_environment()
                    .into_iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("PROMPT"))
                    .and_then(|(_, value)| value.into_string().ok())
                    .unwrap_or_else(|| "$P$G".into());
                env.push(("PROMPT".into(), format!("{CMD_PROMPT}{own}")));
            }
            // Any other shell runs clean; its folder comes from polling.
            _ => {}
        }
    }
}

#[cfg(unix)]
fn hold_place(dirs: &Dirs, exe: PathBuf) -> molf_session::HoldPlace {
    molf_session::HoldPlace { exe, dir: dirs.holders(), log: Some(dirs.hold_log()), conpty: None }
}

/// On Windows from a copy of the holder and of molf's ConPTY under
/// `%LOCALAPPDATA%\molf\hold\<hash>\` (WIN9a): a holder lives for weeks, and
/// a program file a process runs cannot be replaced — the installation's own
/// would stay locked until the last session ends. A copy that cannot be
/// made leaves the holder beside this program, said in the log.
#[cfg(windows)]
fn hold_place(dirs: &Dirs, exe: PathBuf) -> molf_session::HoldPlace {
    let conpty = molf_session::conpty_dir();
    let own: Vec<PathBuf> = conpty
        .iter()
        .flat_map(|dir| ["conpty.dll", "OpenConsole.exe"].map(|name| dir.join(name)))
        .filter(|file| file.is_file())
        .collect();
    let files: Vec<&std::path::Path> = std::iter::once(exe.as_path()).chain(own.iter().map(PathBuf::as_path)).collect();
    let place = |exe: PathBuf, conpty: Option<PathBuf>| molf_session::HoldPlace {
        exe,
        dir: dirs.holders(),
        log: Some(dirs.hold_log()),
        conpty,
    };
    match molf_platform::install::pinned_copy(&dirs.hold_copies(), &files) {
        Ok(copy) => {
            tracing::info!(copy = %copy.display(), "holders run from a copy");
            let name = exe.file_name().map_or_else(|| "molf-hold.exe".into(), |name| name.to_os_string());
            place(copy.join(name), conpty.map(|_| copy.clone()))
        }
        Err(error) => {
            tracing::warn!(holder = %exe.display(), "holders run from the installation, not a copy: {error}");
            place(exe, conpty)
        }
    }
}

/// The `PATH` a session starts from: that of its base environment
/// (`molf_session::base_environment`) — on Windows the registry's of this
/// moment (D266), elsewhere the daemon's.
fn session_path() -> std::ffi::OsString {
    molf_session::base_environment()
        .into_iter()
        .find(|(name, _)| if cfg!(windows) { name.eq_ignore_ascii_case("PATH") } else { name == "PATH" })
        .map(|(_, value)| value)
        .unwrap_or_default()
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
        // Rewritten only when it differs, and then into place: a running
        // shell may be reading it.
        molf_platform::install::write_if_changed(&path, content.as_bytes(), 0o644)?;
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

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;
    use crate::desktop::NoDesktop;

    /// These tests read what a launch says and start nothing.
    const NO_HOLDER: &str = "molf-hold-not-started";

    fn zdotdir(launch: &Launch) -> Option<&str> {
        launch.env.iter().find(|(name, _)| name == "ZDOTDIR").map(|(_, value)| value.as_str())
    }

    /// Integration is only for the shell (`program: None`); which one is
    /// the setting's, so zsh is named there.
    fn shell_config(temp: &tempfile::TempDir) -> DaemonSettings {
        let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
        let mut config = crate::settings::open(&dirs).config();
        config.terminal.shell = Some("/bin/zsh".to_string().try_into().unwrap());
        config
    }

    /// What `dirhelper` did on the laptop (D292): the
    /// scripts went while the daemon ran. The next shell finds them again.
    #[test]
    fn a_shell_after_a_cleaner_finds_its_scripts_again() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
        let launcher = Launcher::install(&dirs, NO_HOLDER.into(), Box::new(NoDesktop));
        let config = shell_config(&temp);
        let zshenv = dirs.shell_dir().join("zsh/.zshenv");
        assert!(zshenv.exists());

        std::fs::remove_dir_all(dirs.shell_dir()).unwrap();
        let launch = launcher.launch(&config, Start { program: None, ..start() });
        // As paths: the launcher joins with `/`, which Windows
        // reads as a separator as well.
        assert_eq!(zdotdir(&launch).map(std::path::Path::new), Some(dirs.shell_dir().join("zsh").as_path()));
        assert_eq!(std::fs::read_to_string(&zshenv).unwrap(), ZSHENV);
    }

    /// When the scripts cannot be written again, zsh starts clean — with the
    /// person's own files — rather than pointed at a `ZDOTDIR` that is empty.
    #[cfg(unix)]
    #[test]
    fn a_shell_without_its_scripts_starts_without_integration() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
        let launcher = Launcher::install(&dirs, NO_HOLDER.into(), Box::new(NoDesktop));
        let config = shell_config(&temp);

        std::fs::remove_dir_all(dirs.shell_dir()).unwrap();
        std::fs::set_permissions(&dirs.support, std::fs::Permissions::from_mode(0o500)).unwrap();
        let launch = launcher.launch(&config, Start { program: None, ..start() });
        std::fs::set_permissions(&dirs.support, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(zdotdir(&launch), None);
        assert!(!launch.env.iter().any(|(name, _)| name == "MOLF_SHELL_DIR"));
    }

    fn start() -> Start {
        Start { cwd: PathBuf::from("/"), program: None, args: Vec::new(), cols: 80, rows: 24, theme: None }
    }

    /// A service manager that names `wayland-9`, and counts how often it
    /// was asked.
    struct Manager(Arc<AtomicUsize>);

    impl DesktopSource for Manager {
        fn desktop(&self) -> Option<Vec<(String, String)>> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Some(vec![("WAYLAND_DISPLAY".into(), "wayland-9".into())])
        }
    }

    fn var<'a>(launch: &'a Launch, name: &str) -> Option<&'a str> {
        launch.env.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }

    fn wayland(name: &str) -> Vec<(String, String)> {
        vec![("WAYLAND_DISPLAY".into(), name.into())]
    }

    /// D321, D322: with no window, the manager's desktop; a connected
    /// window's wins, and the manager is not asked while it is there; once
    /// it leaves, the manager's again. A session taken over from its holder
    /// does not ask at all.
    #[test]
    fn the_desktop_is_a_connected_windows_else_the_managers() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
        let asked = Arc::new(AtomicUsize::new(0));
        let launcher = Launcher::install(&dirs, NO_HOLDER.into(), Box::new(Manager(asked.clone())));
        let config = crate::settings::open(&dirs).config();

        launcher.shape(&config, start());
        assert_eq!(asked.load(Ordering::Relaxed), 0, "a holder's session is not asked about");

        let launch = launcher.launch(&config, start());
        assert_eq!(var(&launch, "WAYLAND_DISPLAY"), Some("wayland-9"));
        assert!(launch.unset.iter().any(|name| name == "DISPLAY"), "what the manager did not name is taken out");

        launcher.set_desktop(7, wayland("wayland-1"));
        let before = asked.load(Ordering::Relaxed);
        let launch = launcher.launch(&config, start());
        assert_eq!(var(&launch, "WAYLAND_DISPLAY"), Some("wayland-1"));
        assert_eq!(asked.load(Ordering::Relaxed), before, "a connected window's desktop is not checked");

        launcher.client_gone(7);
        assert_eq!(launcher.desktop(), Some(wayland("wayland-9")), "a window gone vouches for nothing");
    }

    /// With no manager to ask (macOS, Windows, a test), the last window's
    /// desktop stays after it left: stale perhaps, but all there is.
    #[test]
    fn without_a_manager_the_last_window_is_kept() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
        let launcher = Launcher::install(&dirs, NO_HOLDER.into(), Box::new(NoDesktop));
        assert_eq!(launcher.desktop(), None);
        launcher.set_desktop(1, wayland("wayland-1"));
        launcher.set_desktop(2, wayland("wayland-2"));
        assert_eq!(launcher.desktop(), Some(wayland("wayland-2")), "the newest connected");
        launcher.client_gone(2);
        assert_eq!(launcher.desktop(), Some(wayland("wayland-1")), "the other still connected");
        launcher.client_gone(1);
        assert_eq!(launcher.desktop(), Some(wayland("wayland-2")), "the last said");
    }
}
