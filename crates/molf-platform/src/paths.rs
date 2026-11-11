//! Where molf keeps its files (spec architecture.md, A9).
//!
//! Both roles — window and daemon — resolve their directories here, so
//! a process that spawns its sibling can hand over exactly the directories it
//! was given itself (`as_args`).

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use crate::Platform;

const CONFIG_FLAG: &str = "--config-dir";
const STATE_FLAG: &str = "--state-dir";
const RUNTIME_FLAG: &str = "--runtime-dir";
const SUPPORT_FLAG: &str = "--support-dir";
const CACHE_FLAG: &str = "--cache-dir";

/// The directories of one molf installation.
#[derive(Clone, Debug)]
pub struct Dirs {
    /// `settings.json`, `keymap.json`, `daemon.json`, `schemas/`.
    pub config: PathBuf,
    /// Survives a reboot; written with the atomic ritual (D7).
    pub state: PathBuf,
    /// Survives only the OS session. Sockets live here and nowhere else: a
    /// unix socket path is capped at ~108 bytes, and a state directory under a
    /// deep home would not fit.
    pub runtime: PathBuf,
    /// What the daemon writes for the processes it starts — shell
    /// integration — and rewrites at will. Not the runtime directory: a
    /// temporary directory keeps sockets and locked files, but a cleaner
    /// takes plain files nobody wrote for days (macOS `dirhelper`,
    /// `tmpreaper`), and a zsh pointed at a vanished `.zshenv` starts without
    /// the person's own config (D292).
    pub support: PathBuf,
    /// What may go at any time and is kept a while for convenience: files
    /// sent into a session (D315). Each system's cache, where nothing of
    /// value is expected — and with no space in its path on any of them, so
    /// a path in it pasted into a shell needs no quotes.
    pub cache: PathBuf,
    /// The person's home, read once with the rest of the environment. `None`
    /// in an environment without one, and in tests, which must not depend on
    /// whose machine they run on.
    pub home: Option<PathBuf>,
}

/// The part of the process environment that decides the default directories.
/// A value rather than `std::env` reads scattered through the code, so the
/// macOS layout is tested on Linux and no test has to mutate the environment.
#[derive(Debug, Clone, Default)]
struct Env {
    home: Option<PathBuf>,
    xdg_config_home: Option<PathBuf>,
    xdg_state_home: Option<PathBuf>,
    xdg_data_home: Option<PathBuf>,
    xdg_cache_home: Option<PathBuf>,
    /// macOS's per-user temporary directory, from `confstr` rather than
    /// `$TMPDIR`: the same answer whatever the environment of the process.
    darwin_temp: Option<PathBuf>,
    /// Windows' `FOLDERID_RoamingAppData` and `FOLDERID_LocalAppData`, from
    /// the shell rather than `%APPDATA%`: the same answer whatever the
    /// environment of the process (D207).
    roaming: Option<PathBuf>,
    local: Option<PathBuf>,
    uid: u32,
}

impl Env {
    fn from_process() -> Self {
        // The XDG specification says a relative path in these variables is
        // invalid and must be ignored, and an empty one is the same as unset.
        let absolute = |name: &str| {
            std::env::var_os(name)
                .filter(|value: &OsString| !value.is_empty())
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        #[cfg(unix)]
        return Self {
            home: absolute("HOME"),
            xdg_config_home: absolute("XDG_CONFIG_HOME"),
            xdg_state_home: absolute("XDG_STATE_HOME"),
            xdg_data_home: absolute("XDG_DATA_HOME"),
            xdg_cache_home: absolute("XDG_CACHE_HOME"),
            darwin_temp: darwin_user_temp_dir().or_else(|| absolute("TMPDIR")),
            roaming: None,
            local: None,
            // SAFETY: getuid has no preconditions and cannot fail.
            uid: unsafe { libc::getuid() },
        };
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData};
            let _ = absolute;
            Self {
                home: crate::windows::known_folder(&FOLDERID_Profile),
                roaming: crate::windows::known_folder(&FOLDERID_RoamingAppData),
                local: crate::windows::known_folder(&FOLDERID_LocalAppData),
                ..Self::default()
            }
        }
    }
}

impl Dirs {
    /// Platform defaults, overridden by `--config-dir DIR`, `--state-dir DIR`,
    /// `--runtime-dir DIR`, `--support-dir DIR` and `--cache-dir DIR` (also
    /// spelled `--flag=DIR`) found anywhere in `args`. Unrelated arguments are
    /// ignored: every role has its own.
    pub fn resolve(args: &[String]) -> Dirs {
        resolve_with(Platform::current(), &Env::from_process(), args)
    }

    /// Explicit directories, for tests.
    pub fn new(config: impl Into<PathBuf>, state: impl Into<PathBuf>, runtime: impl Into<PathBuf>) -> Dirs {
        let runtime = runtime.into();
        Dirs {
            config: config.into(),
            state: state.into(),
            support: runtime.clone(),
            cache: runtime.clone(),
            runtime,
            home: None,
        }
    }

    /// The five flags that reproduce these directories in another process.
    /// All five always, even when they are the defaults: the sibling may run
    /// with a different environment, and the point is that it must not matter.
    pub fn as_args(&self) -> Vec<String> {
        let text = |path: &Path| path.to_string_lossy().into_owned();
        vec![
            CONFIG_FLAG.to_string(),
            text(&self.config),
            STATE_FLAG.to_string(),
            text(&self.state),
            RUNTIME_FLAG.to_string(),
            text(&self.runtime),
            SUPPORT_FLAG.to_string(),
            text(&self.support),
            CACHE_FLAG.to_string(),
            text(&self.cache),
        ]
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config.join("settings.json")
    }

    pub fn keymap_file(&self) -> PathBuf {
        self.config.join("keymap.json")
    }

    pub fn daemon_file(&self) -> PathBuf {
        self.config.join("daemon.json")
    }

    pub fn schemas_dir(&self) -> PathBuf {
        self.config.join("schemas")
    }

    pub fn windows_state_file(&self) -> PathBuf {
        self.state.join("windows.json")
    }

    pub fn daemon_log(&self) -> PathBuf {
        daemon_log_with(Platform::current(), &Env::from_process(), &self.state)
    }

    pub fn socket(&self) -> PathBuf {
        self.runtime.join("daemon.sock")
    }

    pub fn lock(&self) -> PathBuf {
        self.runtime.join("daemon.lock")
    }

    /// There while the daemon's start waits for the person to answer the
    /// keyring's password window (DM12b): a window still connecting says
    /// what it waits for. A file rather than a word of the protocol — no
    /// client is served before the sessions are back.
    pub fn keyring_wait(&self) -> PathBuf {
        self.runtime.join("keyring-wait")
    }

    /// Written by the window while [`keyring_wait`](Self::keyring_wait) is
    /// there: the person goes on without history, as if they had closed
    /// the password window (D337).
    pub fn keyring_skip(&self) -> PathBuf {
        self.runtime.join("keyring-wait.skip")
    }

    /// Where sessions find the ssh agent of the newest connection through
    /// `molf-server proxy`: a link moved on every connection, as tmux's
    /// `update-environment` does for `SSH_AUTH_SOCK`.
    pub fn ssh_agent_link(&self) -> PathBuf {
        self.runtime.join("ssh-agent.sock")
    }

    /// Where every session's holder has its socket, `<id>-<pid>.sock`.
    pub fn holders(&self) -> PathBuf {
        self.runtime.join("h")
    }

    /// Laid down before a stop hangs up the holders and taken away once it
    /// is done: a daemon that finds it at its start ends every holder,
    /// rather than bring back sessions a stop was ending.
    pub fn stopping(&self) -> PathBuf {
        self.runtime.join("stopping")
    }

    /// Windows: the copies holders run from, a folder per build
    /// (`install::pinned_copy`) — `%LOCALAPPDATA%\molf\hold`.
    pub fn hold_copies(&self) -> PathBuf {
        self.state.join("hold")
    }

    /// Every holder's lines, beside the daemon's log.
    pub fn hold_log(&self) -> PathBuf {
        self.daemon_log().with_file_name("hold.log")
    }

    /// Files sent into sessions (D315): what an agent reads by the path
    /// pasted for it.
    pub fn files_dir(&self) -> PathBuf {
        self.cache.join("files")
    }

    /// Shell integration scripts.
    pub fn shell_dir(&self) -> PathBuf {
        self.support.join("shell")
    }

    /// Create the runtime directory, private to this user.
    ///
    /// The fallback location is under a world-writable `/tmp`, and the name is
    /// predictable, so somebody else may have made the directory first. A
    /// socket inside a directory another user owns is a socket they can
    /// replace; that is refused rather than repaired.
    ///
    /// On Windows the directory is in the person's profile, whose ACL already
    /// lets in only them, the system and administrators; what is left to
    /// refuse is a link put in its place.
    #[cfg(windows)]
    pub fn ensure_runtime(&self) -> io::Result<()> {
        fs::create_dir_all(&self.runtime)?;
        let metadata = fs::symlink_metadata(&self.runtime)?;
        if !metadata.is_dir() || metadata.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not a directory", self.runtime.display()),
            ));
        }
        Ok(())
    }

    #[cfg(unix)]
    pub fn ensure_runtime(&self) -> io::Result<()> {
        match fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.runtime) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }

        // Not followed: a link in `/tmp` named like ours points wherever its
        // maker wanted.
        let metadata = fs::symlink_metadata(&self.runtime)?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not a directory", self.runtime.display()),
            ));
        }
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        if metadata.uid() != uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} belongs to uid {}, not to uid {uid}", self.runtime.display(), metadata.uid()),
            ));
        }
        if metadata.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(&self.runtime, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
}

fn resolve_with(platform: Platform, env: &Env, args: &[String]) -> Dirs {
    let chosen = flag(args, RUNTIME_FLAG);
    // A runtime directory given by hand without a support one — a test, a
    // portable install — keeps everything of the daemon's together and
    // touches nothing of the person's.
    let support = flag(args, SUPPORT_FLAG).or_else(|| chosen.clone()).unwrap_or_else(|| default_support(platform, env));
    let cache = flag(args, CACHE_FLAG).or_else(|| chosen.clone()).unwrap_or_else(|| default_cache(platform, env));
    let runtime = chosen.unwrap_or_else(|| default_runtime(platform, env));
    let config = flag(args, CONFIG_FLAG).unwrap_or_else(|| default_config(platform, env, &runtime));
    let state = flag(args, STATE_FLAG).unwrap_or_else(|| default_state(platform, env, &runtime));
    Dirs { config, state, runtime, support, cache, home: env.home.clone() }
}

// A process without a home is a broken environment, not a reason to scatter
// files over the working directory: config and state then live beside the
// sockets, and are lost with the OS session like they are.

fn default_config(platform: Platform, env: &Env, runtime: &Path) -> PathBuf {
    if platform == Platform::Windows {
        return env.roaming.as_ref().map_or_else(|| runtime.join("config"), |roaming| roaming.join("molf"));
    }
    match (platform, &env.xdg_config_home, &env.home) {
        (Platform::Linux, Some(base), _) => base.join("molf"),
        (Platform::Linux, None, Some(home)) => home.join(".config").join("molf"),
        (Platform::MacOs, _, Some(home)) => home.join("Library").join("Application Support").join("molf"),
        (_, _, _) => runtime.join("config"),
    }
}

/// On Windows the state is the machine's, not the person's across
/// machines: `windows.json` speaks of this machine's monitors, so it lives in
/// Local, not Roaming (spec/windows.md).
fn default_state(platform: Platform, env: &Env, runtime: &Path) -> PathBuf {
    if platform == Platform::Windows {
        return env.local.as_ref().map_or_else(|| runtime.join("state"), |local| local.join("molf"));
    }
    match (platform, &env.xdg_state_home, &env.home) {
        (Platform::Linux, Some(base), _) => base.join("molf"),
        (Platform::Linux, None, Some(home)) => home.join(".local").join("state").join("molf"),
        (Platform::MacOs, _, Some(home)) => home.join("Library").join("Application Support").join("molf").join("state"),
        (_, _, _) => runtime.join("state"),
    }
}

/// One place per user and machine, whoever asks and from where (D207). The
/// daemon a window started and the one `molf-server proxy` reaches through
/// ssh must be the same daemon, and the environment is exactly what differs
/// between the two: `XDG_RUNTIME_DIR` is set in a desktop session and absent
/// or different in `ssh host cmd` — two directories, two locks, two daemons
/// (research/remote-ssh §1). So nothing from the environment decides it.
fn default_runtime(platform: Platform, env: &Env) -> PathBuf {
    let per_user = format!("molf-{}", env.uid);
    match platform {
        Platform::Linux => PathBuf::from("/tmp").join(per_user),
        Platform::MacOs => env.darwin_temp.clone().unwrap_or_else(|| PathBuf::from("/tmp")).join(per_user),
        // Not `%TEMP%`: Storage Sense and Disk Cleanup empty it, and with it
        // the scripts the sessions run (D292 tells the same story
        // on macOS). Local is the machine's and is left alone.
        Platform::Windows => env
            .local
            .as_ref()
            .map_or_else(|| std::env::temp_dir().join(per_user), |local| local.join("molf").join("run")),
    }
}

/// Where the daemon writes what its sessions read, kept for as long as the
/// person keeps the machine: each system's place for an application's own
/// files. Nothing from the environment matters for finding the daemon here —
/// only the daemon reads this, and hands the paths to what it starts.
fn default_support(platform: Platform, env: &Env) -> PathBuf {
    match platform {
        // Where mise keeps its shims; `~/.cache` is emptied by cleaners
        // that mean to lose nothing but time.
        Platform::Linux => match (&env.xdg_data_home, &env.home) {
            (Some(base), _) => base.join("molf"),
            (None, Some(home)) => home.join(".local").join("share").join("molf"),
            (None, None) => default_runtime(platform, env),
        },
        // Beside the settings, as Orca keeps its shell wrappers; the space
        // in the path reaches the shells as an environment value, unquoted.
        Platform::MacOs => match &env.home {
            Some(home) => home.join("Library").join("Application Support").join("molf"),
            None => default_runtime(platform, env),
        },
        // Already out of `%TEMP%`.
        Platform::Windows => default_runtime(platform, env),
    }
}

/// Each system's cache for an application: emptied by cleaners at will,
/// which is what files sent into a session are fit for. Not the runtime
/// directory: a temporary directory's cleaner takes a file nobody touched
/// for days (D292), and `claude --resume` a week later reads it by its path.
fn default_cache(platform: Platform, env: &Env) -> PathBuf {
    match platform {
        Platform::Linux => match (&env.xdg_cache_home, &env.home) {
            (Some(base), _) => base.join("molf"),
            (None, Some(home)) => home.join(".cache").join("molf"),
            (None, None) => default_runtime(platform, env),
        },
        Platform::MacOs => match &env.home {
            Some(home) => home.join("Library").join("Caches").join("molf"),
            None => default_runtime(platform, env),
        },
        Platform::Windows => {
            env.local.as_ref().map_or_else(|| default_runtime(platform, env), |local| local.join("molf").join("cache"))
        }
    }
}

/// `confstr(_CS_DARWIN_USER_TEMP_DIR)`: the `/var/folders/…/T/` launchd
/// gives the user, which `$TMPDIR` names in a GUI session but need not in
/// every other one.
#[cfg(target_os = "macos")]
fn darwin_user_temp_dir() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: the buffer and its length are ours; confstr writes at most that.
    let len = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr().cast(), buf.len()) };
    if len == 0 || len > buf.len() {
        return None;
    }
    buf.truncate(len - 1);
    Some(PathBuf::from(OsString::from_vec(buf)))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn darwin_user_temp_dir() -> Option<PathBuf> {
    None
}

/// macOS keeps logs where Console.app looks for them — but only in the default
/// layout. A state directory chosen with `--state-dir` (a test, a portable
/// install) keeps its log with it, otherwise two installations would write
/// into one file.
fn daemon_log_with(platform: Platform, env: &Env, state: &Path) -> PathBuf {
    if platform == Platform::MacOs
        && let Some(home) = &env.home
        && state == default_state(platform, env, Path::new(""))
    {
        return home.join("Library").join("Logs").join("molf").join("daemon.log");
    }
    state.join("daemon.log")
}

/// `--flag DIR` or `--flag=DIR`; the last occurrence wins, as with most CLIs.
fn flag(args: &[String], name: &str) -> Option<PathBuf> {
    let mut found = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == name {
            if let Some(value) = iter.next() {
                found = Some(PathBuf::from(value));
            }
        } else if let Some(value) = arg.strip_prefix(name).and_then(|rest| rest.strip_prefix('=')) {
            found = Some(PathBuf::from(value));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Env {
        Env {
            home: Some(PathBuf::from("/home/ada")),
            xdg_config_home: None,
            xdg_state_home: None,
            xdg_data_home: None,
            xdg_cache_home: None,
            darwin_temp: Some(PathBuf::from("/var/folders/xy/T")),
            roaming: Some(PathBuf::from("C:\\Users\\ada\\AppData\\Roaming")),
            local: Some(PathBuf::from("C:\\Users\\ada\\AppData\\Local")),
            uid: 1000,
        }
    }

    /// Settings roam with the person; state, sockets and scripts stay with
    /// the machine, out of `%TEMP%` (spec/windows.md).
    #[test]
    fn windows_defaults_split_roaming_and_local() {
        let dirs = resolve_with(Platform::Windows, &env(), &[]);
        assert_eq!(dirs.config, PathBuf::from("C:\\Users\\ada\\AppData\\Roaming").join("molf"));
        assert_eq!(dirs.state, PathBuf::from("C:\\Users\\ada\\AppData\\Local").join("molf"));
        assert_eq!(dirs.runtime, PathBuf::from("C:\\Users\\ada\\AppData\\Local").join("molf").join("run"));
        assert_eq!(dirs.support, dirs.runtime, "Local is left alone already");
        assert_eq!(dirs.cache, PathBuf::from("C:\\Users\\ada\\AppData\\Local").join("molf").join("cache"));
        assert_eq!(daemon_log_with(Platform::Windows, &env(), &dirs.state), dirs.state.join("daemon.log"));
    }

    #[test]
    fn linux_defaults_follow_xdg() {
        let dirs = resolve_with(Platform::Linux, &env(), &[]);
        assert_eq!(dirs.config, PathBuf::from("/home/ada/.config/molf"));
        assert_eq!(dirs.state, PathBuf::from("/home/ada/.local/state/molf"));
        assert_eq!(dirs.runtime, PathBuf::from("/tmp/molf-1000"), "never XDG_RUNTIME_DIR (D207)");
        assert_eq!(dirs.support, PathBuf::from("/home/ada/.local/share/molf"));
        assert_eq!(dirs.shell_dir(), PathBuf::from("/home/ada/.local/share/molf/shell"));
        assert_eq!(dirs.files_dir(), PathBuf::from("/home/ada/.cache/molf/files"));
        assert_eq!(dirs.home, Some(PathBuf::from("/home/ada")));

        let custom = Env {
            xdg_config_home: Some(PathBuf::from("/cfg")),
            xdg_state_home: Some(PathBuf::from("/st")),
            xdg_data_home: Some(PathBuf::from("/data")),
            xdg_cache_home: Some(PathBuf::from("/cache")),
            ..env()
        };
        let dirs = resolve_with(Platform::Linux, &custom, &[]);
        assert_eq!(dirs.support, PathBuf::from("/data/molf"));
        assert_eq!(dirs.cache, PathBuf::from("/cache/molf"));
        assert_eq!(dirs.config, PathBuf::from("/cfg/molf"));
        assert_eq!(dirs.state, PathBuf::from("/st/molf"));
        assert_eq!(dirs.runtime, PathBuf::from("/tmp/molf-1000"));
    }

    #[test]
    fn macos_defaults_live_in_library() {
        let dirs = resolve_with(Platform::MacOs, &env(), &[]);
        assert_eq!(dirs.config, PathBuf::from("/home/ada/Library/Application Support/molf"));
        assert_eq!(dirs.state, PathBuf::from("/home/ada/Library/Application Support/molf/state"));
        assert_eq!(dirs.runtime, PathBuf::from("/var/folders/xy/T/molf-1000"));
        assert_eq!(dirs.support, PathBuf::from("/home/ada/Library/Application Support/molf"), "not T/: dirhelper");
        assert_eq!(
            dirs.cache,
            PathBuf::from("/home/ada/Library/Caches/molf"),
            "no space: a pasted path needs no quotes"
        );
        assert_eq!(
            daemon_log_with(Platform::MacOs, &env(), &dirs.state),
            PathBuf::from("/home/ada/Library/Logs/molf/daemon.log"),
        );
        assert_eq!(
            daemon_log_with(Platform::MacOs, &env(), Path::new("/portable/state")),
            PathBuf::from("/portable/state/daemon.log"),
        );
        assert_eq!(
            daemon_log_with(Platform::Linux, &env(), Path::new("/home/ada/.local/state/molf")),
            PathBuf::from("/home/ada/.local/state/molf/daemon.log"),
        );
    }

    #[test]
    fn flags_override_and_round_trip() {
        let args: Vec<String> = ["attach", "--config-dir", "/c", "--state-dir=/s", "--verbose", "--runtime-dir", "/r"]
            .iter()
            .map(|arg| arg.to_string())
            .collect();
        let dirs = resolve_with(Platform::Linux, &env(), &args);
        assert_eq!(dirs.config, PathBuf::from("/c"));
        assert_eq!(dirs.state, PathBuf::from("/s"));
        assert_eq!(dirs.runtime, PathBuf::from("/r"));
        assert_eq!(dirs.support, PathBuf::from("/r"), "a runtime given by hand takes the support files along");
        assert_eq!(dirs.cache, PathBuf::from("/r"), "and the cache");

        // What the window hands the daemon it starts: the defaults, all five.
        let defaults = resolve_with(Platform::Linux, &env(), &[]);
        let daemon = resolve_with(Platform::Linux, &Env::default(), &defaults.as_args());
        assert_eq!(daemon.support, PathBuf::from("/home/ada/.local/share/molf"));
        assert_eq!(daemon.cache, PathBuf::from("/home/ada/.cache/molf"));

        let again = resolve_with(Platform::MacOs, &Env::default(), &dirs.as_args());
        assert_eq!(
            (again.config, again.state, again.runtime, again.support, again.cache),
            (dirs.config, dirs.state, dirs.runtime, dirs.support, dirs.cache)
        );
    }

    #[test]
    fn file_helpers() {
        let dirs = Dirs::new("/c", "/s", "/r");
        assert_eq!(dirs.settings_file(), PathBuf::from("/c/settings.json"));
        assert_eq!(dirs.keymap_file(), PathBuf::from("/c/keymap.json"));
        assert_eq!(dirs.daemon_file(), PathBuf::from("/c/daemon.json"));
        assert_eq!(dirs.schemas_dir(), PathBuf::from("/c/schemas"));
        assert_eq!(dirs.windows_state_file(), PathBuf::from("/s/windows.json"));
        assert_eq!(dirs.socket(), PathBuf::from("/r/daemon.sock"));
        assert_eq!(dirs.lock(), PathBuf::from("/r/daemon.lock"));
        assert_eq!(dirs.shell_dir(), PathBuf::from("/r/shell"));
    }

    #[test]
    fn no_home_falls_into_the_runtime_directory() {
        let homeless = Env { home: None, ..env() };
        let dirs = resolve_with(Platform::Linux, &homeless, &[]);
        assert_eq!(dirs.config, PathBuf::from("/tmp/molf-1000/config"));
        assert_eq!(dirs.state, PathBuf::from("/tmp/molf-1000/state"));
        assert_eq!(dirs.support, PathBuf::from("/tmp/molf-1000"));
    }

    #[cfg(unix)]
    #[test]
    fn runtime_directory_is_private() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path(), temp.path(), temp.path().join("deep").join("run"));
        dirs.ensure_runtime().unwrap();
        let mode = fs::metadata(&dirs.runtime).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        fs::set_permissions(&dirs.runtime, fs::Permissions::from_mode(0o755)).unwrap();
        dirs.ensure_runtime().unwrap();
        let mode = fs::metadata(&dirs.runtime).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "a loose directory of ours is tightened");

        let elsewhere = temp.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        let linked = Dirs::new(temp.path(), temp.path(), &link);
        assert!(linked.ensure_runtime().is_err(), "a link is not followed");
    }
}
