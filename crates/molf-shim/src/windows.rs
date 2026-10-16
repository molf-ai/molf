//! The shim proper. The rules are the `/bin/sh` shim's (molf-agents,
//! `shim.rs`), each written down there; what differs here is what Windows
//! makes differ:
//!
//! - **The search** walks `PATH` the way `cmd.exe` does, every name `PATHEXT`
//!   allows in each directory — `claude.exe`, then the `claude.cmd` npm
//!   writes — and skips the directory this program sits in.
//! - **No `exec`.** The real CLI is a child; this process waits for it and
//!   exits with its code, all 32 bits. Ctrl+C reaches both, since they share
//!   the console: here it is ignored by a handler that returns TRUE (not
//!   `SetConsoleCtrlHandler(NULL)`, which the child would inherit), and the
//!   CLI decides what it means. The CLI is put in a job that ends it if this
//!   process is killed, and lets what it starts outlive it, as an `exec`ed
//!   agent's children would (`SILENT_BREAKAWAY_OK`).
//! - **The loop with another wrapper.** On Unix it is told from a nested
//!   launch by the pid an `exec` chain keeps. Here every step has a pid of
//!   its own, so the sign is the exact chain instead (plan/windows.md): this
//!   process's parent is what the shim chose last time — or `cmd.exe`
//!   running it, when it was a `.cmd` — its grandparent is that shim, and the
//!   arguments are the same. Then the search resumes after the last choice. A
//!   depth limit catches any loop the sign misses.
//! - **The run id** is this process's pid: it lives exactly as long as the
//!   agent (D270).

use std::{
    ffi::{OsStr, OsString},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    process::Command,
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, TRUE},
    System::{
        Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler},
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        },
        Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
};

/// Deeper than any honest nesting of agents in agents.
const MAX_DEPTH: u32 = 16;

/// What the daemon wrote beside this copy (molf-agents, `shim::config`).
#[derive(Default)]
struct Config {
    inject: Vec<OsString>,
    needs_file: Option<PathBuf>,
    stand_aside: Vec<String>,
}

pub fn run() -> i32 {
    let me = std::env::current_exe().unwrap_or_default();
    let name = me.file_stem().map(OsStr::to_os_string).unwrap_or_default();
    let shown = name.to_string_lossy().into_owned();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();

    let depth = var("MOLF_SHIM_DEPTH").and_then(|depth| depth.parse::<u32>().ok()).unwrap_or(0) + 1;
    if depth > MAX_DEPTH {
        eprintln!("{shown}: molf's shim keeps finding itself on PATH; giving up");
        return 127;
    }
    let fingerprint = fingerprint(&args);
    let resume_after = looped(&fingerprint).then(|| var("MOLF_SHIM_CHOSE").map(PathBuf::from)).flatten();
    let own_dir = me.parent().and_then(|dir| std::fs::canonicalize(dir).ok());
    let Some(real) = find(&name, own_dir.as_deref(), resume_after.as_deref()) else {
        eprintln!("{shown}: command not found");
        return 127;
    };

    let config = read_config(&me.with_extension("shim"));
    let socket = var("MOLF_SOCKET").unwrap_or_default();
    let session = var("MOLF_SESSION").unwrap_or_default();
    let incarnation = var("MOLF_INCARNATION").unwrap_or_default();
    let here = format!("{socket} {session} {incarnation}");
    let attach = !socket.is_empty()
        && !session.is_empty()
        && !incarnation.is_empty()
        && var("MOLF_AGENT_OF").as_deref() != Some(here.as_str())
        && config.needs_file.as_deref().is_none_or(Path::is_file)
        && !stands_aside(&args, &config.stand_aside);

    let mut command = Command::new(&real);
    command
        .env("MOLF_SHIM_PID", std::process::id().to_string())
        .env("MOLF_SHIM_CHOSE", &real)
        .env("MOLF_SHIM_ARGV", &fingerprint)
        .env("MOLF_SHIM_DEPTH", depth.to_string());
    if attach {
        let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs());
        command
            .env("MOLF_AGENT_RUN", format!("{}-{seconds}", std::process::id()))
            .env("MOLF_AGENT_OF", &here)
            .args(&config.inject);
    }
    command.args(&args);

    // SAFETY: a handler that only answers.
    unsafe { SetConsoleCtrlHandler(Some(ignore_interrupt), TRUE) };
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!("{shown}: {}: {error}", real.display());
            return 126;
        }
    };
    let _job = Job::around(child.as_raw_handle());
    match child.wait() {
        // `code()` is the whole 32-bit exit code on Windows; `exit` hands it
        // to ExitProcess as it is.
        Ok(status) => status.code().unwrap_or(1),
        Err(_) => 1,
    }
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// Ctrl+C and Ctrl+Break are the CLI's to act on; closing the console and
/// logging off end this process as they would without a handler.
unsafe extern "system" fn ignore_interrupt(kind: u32) -> i32 {
    i32::from(kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT)
}

/// The arguments as one string, to tell a relaunch of the same command.
fn fingerprint(args: &[OsString]) -> String {
    args.iter().map(|arg| arg.to_string_lossy()).collect::<Vec<_>>().join("\u{1f}")
}

/// Whether this launch is a wrapper's relaunch of the shim's last choice
/// (see the module doc), rather than somebody starting the CLI anew.
fn looped(fingerprint: &str) -> bool {
    let (Some(chose), Some(shim), Some(argv)) = (var("MOLF_SHIM_CHOSE"), var("MOLF_SHIM_PID"), var("MOLF_SHIM_ARGV"))
    else {
        return false;
    };
    if argv != fingerprint {
        return false;
    }
    let Ok(shim) = shim.parse::<u32>() else { return false };
    let parents = parents();
    let Some(&parent) = parents.iter().find(|(pid, _)| *pid == std::process::id()).map(|(_, parent)| parent) else {
        return false;
    };
    let Some(&grandparent) = parents.iter().find(|(pid, _)| *pid == parent).map(|(_, grandparent)| grandparent) else {
        return false;
    };
    if grandparent != shim {
        return false;
    }
    let Some(image) = image_of(parent) else { return false };
    let chose = Path::new(&chose);
    let script =
        chose.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
    same_path(&image, chose) || (script && image.file_name().is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe")))
}

/// Every process and its parent, from one snapshot.
fn parents() -> Vec<(u32, u32)> {
    let mut found = Vec::new();
    // SAFETY: a snapshot handle we own and close, an entry with its size set.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot as isize == -1 {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            found.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    found
}

/// The full path of a process's program.
fn image_of(pid: u32) -> Option<PathBuf> {
    // SAFETY: a handle we own and close; a buffer of the length given.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 32 * 1024];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        ok.then(|| PathBuf::from(OsString::from_wide(&buffer[..len as usize])))
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    let canonical = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let lower = |path: PathBuf| {
        path.as_os_str()
            .encode_wide()
            .map(|c| if c < 128 { (c as u8).to_ascii_lowercase() as u16 } else { c })
            .collect::<Vec<_>>()
    };
    lower(canonical(a)) == lower(canonical(b))
}

/// The real CLI: the first `name` + a `PATHEXT` extension in a `PATH`
/// directory other than this program's own, after `resume_after` when there
/// is one.
fn find(name: &OsStr, own_dir: Option<&Path>, resume_after: Option<&Path>) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    let mut resume_after = resume_after.map(Path::to_path_buf);
    for dir in std::env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if own_dir.is_some_and(|own| std::fs::canonicalize(&dir).is_ok_and(|dir| dir == own)) {
            continue;
        }
        for ext in extensions.split(';').filter(|ext| !ext.is_empty()) {
            let mut file = name.to_os_string();
            file.push(ext.to_ascii_lowercase());
            let candidate = dir.join(file);
            if !candidate.is_file() {
                continue;
            }
            if let Some(after) = &resume_after {
                if same_path(&candidate, after) {
                    resume_after = None;
                }
                continue;
            }
            return Some(candidate);
        }
    }
    None
}

/// Whether the user passed a flag the injected words would fight with,
/// before any `--`.
fn stands_aside(args: &[OsString], flags: &[String]) -> bool {
    args.iter().map(|arg| arg.to_string_lossy()).take_while(|arg| arg != "--").any(|arg| {
        flags.iter().any(|flag| {
            arg == flag.as_str() || arg.strip_prefix(flag.as_str()).is_some_and(|rest| rest.starts_with('='))
        })
    })
}

/// The daemon's lines; a file that is missing or not ours adds nothing.
fn read_config(path: &Path) -> Config {
    let Ok(text) = std::fs::read_to_string(path) else { return Config::default() };
    let mut lines = text.lines();
    if lines.next() != Some("molf-shim 1") {
        return Config::default();
    }
    let mut config = Config::default();
    for line in lines {
        match line.split_once('\t') {
            Some(("inject", word)) => config.inject.push(word.into()),
            Some(("needs", path)) => config.needs_file = Some(path.into()),
            Some(("aside", flag)) => config.stand_aside.push(flag.to_string()),
            _ => {}
        }
    }
    config
}

/// The job the CLI runs in: it ends with this process, and what the CLI
/// starts does not.
struct Job(HANDLE);

impl Job {
    fn around(process: std::os::windows::io::RawHandle) -> Option<Self> {
        // SAFETY: plain calls on a job handle we create and own.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let job = Job(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
            let set = SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            (set != 0 && AssignProcessToJobObject(job.0, process as HANDLE) != 0).then_some(job)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: closed once.
        unsafe { CloseHandle(self.0) };
    }
}
