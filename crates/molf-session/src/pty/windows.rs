//! The pseudoconsole under a session on Windows (spec/windows.md WIN8,
//! WIN9a), owned by the session's holder (`molf-hold`, `held.rs`), which
//! outlives this daemon.
//!
//! **Which ConPTY.** molf's own `conpty.dll` and `OpenConsole.exe` from the
//! `Microsoft.Windows.Console.ConPTY` package, beside the program (or in
//! `MOLF_CONPTY`), as WezTerm, VS Code and herdr ship theirs: since 1.22 it
//! passes a program's VT through — OSC 7/133/9;9, the kitty keyboard, mouse,
//! synchronized output — where the system's re-renders the screen. The
//! system's is the fallback, and `MOLF_CONPTY=system` asks for it. The daemon
//! chooses once, at its start, and tells every holder where to load it from.
//!
//! **What the daemon does itself.** Only the process that made a
//! pseudoconsole may resize it, and its pipes would have to be duplicated
//! into every new daemon: so input and size go to the holder as frames, and
//! the holder writes and resizes. What the daemon still does here is what a
//! process may do to any console: find what runs in it, by the program's pid
//! from the holder's hello (WIN12). The environment and the program's path
//! are worked out here too, from the registry's environment of this moment
//! (WIN10): the holder only starts what it is given.
//!
//! **How a session ends** — the console released at the start, closed a
//! moment after the program's exit, the hang-up and its grace, the job of
//! the session's processes — is the holder's (`molf-hold`,
//! `holder_windows.rs`).

use std::{
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use molf_platform::windows::inspect;

use super::{
    default_env,
    held::{self, Hold, Pending, Split},
};
use crate::{Exit, Foreground, Kept, Launch, PtyId, Shared, Size};

pub(crate) type Ends = held::Ends<HolderInput>;

/// The program's input, sent to the holder, which writes it into the
/// console: only it holds the console's input pipe.
pub(crate) struct HolderInput(Arc<Hold>);

impl Write for HolderInput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.control.input(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Chooses the ConPTY now rather than at the first session (`choose_conpty`).
pub(crate) fn choose() {
    let _ = chosen_conpty();
}

/// The folder of molf's own ConPTY this process chose, found once; `None` is
/// the system's.
pub(crate) fn chosen_conpty() -> Option<PathBuf> {
    static CHOSEN: OnceLock<Option<PathBuf>> = OnceLock::new();
    CHOSEN
        .get_or_init(|| {
            let forced_system = std::env::var_os("MOLF_CONPTY").is_some_and(|v| v == "system");
            let own = if forced_system {
                None
            } else {
                conpty_dirs().into_iter().find(|dir| dir.join("conpty.dll").is_file())
            };
            match &own {
                Some(dir) => tracing::info!(dir = %dir.display(), "ConPTY: molf's own"),
                None => tracing::info!("ConPTY: the system's"),
            }
            own
        })
        .clone()
}

/// Where molf's `conpty.dll` may lie: `MOLF_CONPTY`, beside the program,
/// and one up — a test binary runs from `target\debug\deps`.
fn conpty_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("MOLF_CONPTY").map(PathBuf::from).into_iter().collect();
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        dirs.push(exe_dir.clone());
        if let Some(up) = exe_dir.parent() {
            dirs.push(up.to_path_buf());
        }
    }
    dirs
}

/// The program in its holder's pseudoconsole, as the session keeps it.
pub(crate) struct Terminal {
    pid: u32,
    hold: Arc<Hold>,
}

impl Terminal {
    /// A holder with a pseudoconsole of `size` and the program in it. An
    /// error means there is no program: it could not be found or started,
    /// or its folder is not there — as on Unix, not an exit.
    pub(crate) fn spawn(id: PtyId, launch: &Launch, size: Size) -> io::Result<(Self, Ends, Kept)> {
        let env = environment(id, launch);
        let program = resolve(&launch.program, &env)?;
        // One start at a time in this process (`spawn_guard`): the pipe the
        // holder says `ready` on is inheritable while it starts, and a
        // process started beside it would keep it — and the daemon reading.
        let held = {
            let _one_at_a_time = spawn_guard();
            held::start(id, launch, size, &program.to_string_lossy(), |command| {
                command.env_clear().envs(env);
            })?
        };
        Self::from_held(held)
    }

    pub(crate) fn connect(socket: &Path, within: Duration) -> Result<Pending, molf_hold::client::Refused> {
        held::connect(socket, within)
    }

    pub(crate) fn adopt(pending: Pending) -> io::Result<(Self, Ends, Kept)> {
        Self::from_held(pending.held)
    }

    fn from_held(held: molf_hold::client::Held) -> io::Result<(Self, Ends, Kept)> {
        let Split { hold, reader, kept, child, exited } = held::split(held);
        let writer = HolderInput(hold.clone());
        Ok((Self { pid: child as u32, hold: hold.clone() }, Ends { writer, reader, hold, exited }, kept))
    }

    /// The program's pid.
    pub(crate) fn child_id(&self) -> u32 {
        self.pid
    }

    pub(crate) fn resize(&self, size: Size) {
        if let Err(error) = self.hold.control.resize(size.cols, size.rows) {
            tracing::debug!(target: "molf_session::pty", "no resize: {error}");
        }
    }

    pub(crate) fn hang_up(&self) {
        self.hold.hang_up();
    }

    pub(crate) fn release(&self) {
        self.hold.release();
    }

    pub(crate) fn abandon(&self) {
        self.hold.abandon();
    }

    pub(crate) fn note(&self, blob: &[u8]) {
        self.hold.note(blob);
    }

    pub(crate) fn checkpoint(&self, shared: &Shared) {
        held::checkpoint(shared, &self.hold);
    }

    #[cfg(test)]
    pub(crate) fn checkpoint_raw(&self, offset: u64, blob: &[u8]) {
        self.hold.checkpoint_raw(offset, blob);
    }

    /// The program the person runs in the shell, if any: the newest child
    /// of the session's program, console hosts aside. Without one, the
    /// session's own program, its leader. Windows has no foreground group;
    /// the tree is what there is (spec/windows.md).
    pub(crate) fn foreground(&self) -> Option<Foreground> {
        let all = inspect::snapshot();
        let kids = |pid: u32| {
            inspect::children(&all, pid)
                .into_iter()
                .filter(|entry| !inspect::is_console_host(&entry.name))
                .collect::<Vec<_>>()
        };
        // The shell itself: through a launcher of Git for Windows to the
        // `bash.exe` it starts, which is the session's program in all but
        // name.
        let mut shell = self.pid;
        while inspect::image(shell).is_some_and(|image| inspect::is_launcher(&image)) {
            match kids(shell).as_slice() {
                [only] => shell = only.pid,
                _ => break,
            }
        }
        let (pid, name, leader) = match kids(shell).pop().or_else(|| self.escaped(&all, shell)) {
            Some(entry) => (entry.pid, entry.name, false),
            None => (shell, all.iter().find(|entry| entry.pid == shell)?.name.clone(), true),
        };
        let comm = Path::new(&name).file_stem().map_or(name.clone(), |stem| stem.to_string_lossy().into_owned());
        Some(Foreground { pid: pid as i32, comm, cwd: inspect::cwd(pid), leader })
    }

    /// What an MSYS shell runs, which Windows does not count as its child:
    /// Git Bash's `exec` starts the program from a forked process that then
    /// ends, and an MSYS program does not even carry the session's
    /// variables in its Windows environment (measured: `sleep` had none).
    /// What it shares with the shell is the console: of the processes
    /// attached to this session's pseudoconsole — its process list, as a
    /// terminal's on Unix — the oldest one started after the shell is the
    /// command typed. Only for a shell of MSYS (its `msys-2.0.dll` beside
    /// it): other shells' programs are their children.
    fn escaped(&self, all: &[inspect::Entry], shell: u32) -> Option<inspect::Entry> {
        let image = inspect::image(shell)?;
        if !image.parent().is_some_and(|dir| dir.join("msys-2.0.dll").is_file()) {
            return None;
        }
        let born = inspect::created(shell)?;
        let attached = {
            let _no_starts = spawn_guard();
            inspect::console_processes(shell)?
        };
        let mut found: Vec<(u64, inspect::Entry)> = attached
            .into_iter()
            .filter(|&pid| pid != shell && pid != self.pid)
            .filter_map(|pid| all.iter().find(|entry| entry.pid == pid))
            .filter(|entry| !inspect::is_console_host(&entry.name))
            .filter_map(|entry| Some((inspect::created(entry.pid)?, entry.clone())))
            .filter(|(at, _)| *at > born)
            .collect();
        found.sort_by_key(|(at, _)| *at);
        found.into_iter().next().map(|(_, entry)| entry)
    }
}

/// Held while a holder starts, and by whoever in the daemon starts a
/// process with `std::process::Command`: std passes every inheritable
/// handle to its child, and the pipe a holder says `ready` on is
/// inheritable while the holder starts. A child started in that moment
/// keeps the pipe open for as long as it lives, and the daemon waits for
/// the end of that line as long. (Before holders it was ConPTY's own
/// handles, inheritable for a moment while its console server starts:
/// `setx` beside a test's session kept its `ping` alive.)
fn spawn_guard() -> std::sync::MutexGuard<'static, ()> {
    static SPAWN: Mutex<()> = Mutex::new(());
    SPAWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn start_guard() -> Option<std::sync::MutexGuard<'static, ()>> {
    Some(spawn_guard())
}

/// Two keys in the form ConPTY can read (`keys`).
pub(crate) use super::keys::for_conpty as key_bytes;

/// The session's environment: the person's as the registry has it now
/// (D266) — what `CreateEnvironmentBlock` makes for a new logon, as Explorer
/// does — then what identifies the session, then the launch's own. Sorted
/// without regard to case, one entry per name, as CreateProcess wants it.
fn environment(id: PtyId, launch: &Launch) -> Vec<(OsString, OsString)> {
    let mut env = crate::base_environment();
    let mut set = |name: &str, value: &str| {
        env.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        env.push((name.into(), value.into()));
    };
    for (name, value) in default_env(id).iter().chain(&launch.env) {
        set(name, value);
    }
    env.retain(|(name, _)| !launch.unset.iter().any(|unset| name.eq_ignore_ascii_case(unset.as_str())));
    env.sort_by_key(|(name, _)| name.to_string_lossy().to_uppercase());
    env
}

/// What a session starts from on Windows: the person's environment as a new
/// logon would have it, read again for every session (D266), so a program
/// installed while the daemon runs is found by the next tab.
pub(crate) fn base_environment() -> Vec<(OsString, OsString)> {
    molf_platform::system::logon_environment()
}

/// The program's full path. A bare name is looked for on the session's
/// `PATH` — the fresh one, not the daemon's — with `PATHEXT`, as the shell
/// would; CreateProcess would only search the daemon's.
fn resolve(program: &str, env: &[(OsString, OsString)]) -> io::Result<PathBuf> {
    let path = Path::new(program);
    if path.components().count() > 1 || path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let var = |name: &str| env.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
    let extensions = var("PATHEXT").map_or_else(|| ".COM;.EXE".to_string(), |v| v.to_string_lossy().into_owned());
    let has_extension = path.extension().is_some();
    for dir in std::env::split_paths(&var("PATH").unwrap_or_default()) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if has_extension && dir.join(path).is_file() {
            return Ok(dir.join(path));
        }
        for ext in
            extensions.split(';').filter(|ext| ext.eq_ignore_ascii_case(".exe") || ext.eq_ignore_ascii_case(".com"))
        {
            let candidate = dir.join(format!("{program}{}", ext.to_ascii_lowercase()));
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, format!("{program}: not found on PATH")))
}

/// The exit code, all 32 bits: a code past 255 is what a crash looks like.
pub(crate) fn exit_of(code: i32) -> Exit {
    Exit::Code(code)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    fn quoted(arg: &str) -> String {
        String::from_utf16(&molf_platform::windows::quote(OsStr::new(arg))).unwrap()
    }

    #[test]
    fn arguments_are_quoted_as_the_c_runtime_reads_them() {
        assert_eq!(quoted("plain"), "plain");
        assert_eq!(quoted(""), "\"\"");
        assert_eq!(quoted("two words"), "\"two words\"");
        assert_eq!(quoted(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quoted(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(quoted(r"C:\no\space"), r"C:\no\space");
    }
}
