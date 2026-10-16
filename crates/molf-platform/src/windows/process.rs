//! Processes as Windows tells of them: who is whose child, which program it
//! runs, its command line and its folder. There is no process group and no
//! foreground group to ask the kernel for (plan/windows.md): the daemon finds
//! what runs in a session by walking the tree under its shell.
//!
//! The command line and the folder live in the process's own memory (its
//! PEB), the way WezTerm's `procinfo` and herdr read them. The offsets are
//! x86_64's — the only Windows molf builds for (D269).

use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};

use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{
        Diagnostics::{
            Debug::ReadProcessMemory,
            ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
            },
        },
        Threading::{
            GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ, QueryFullProcessImageNameW,
        },
    },
};

use super::{Handle, from_wide};

/// One process in a snapshot of all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub pid: u32,
    pub parent: u32,
    /// The program's file name, `pwsh.exe`.
    pub name: String,
}

/// Every process now, with its parent.
pub fn snapshot() -> Vec<Entry> {
    let mut found = Vec::new();
    // SAFETY: a plain call; the handle is owned right after.
    let Ok(snapshot) = Handle::checked(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return found;
    };
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: a snapshot handle we own and an entry with its size set.
    let mut more = unsafe { Process32FirstW(snapshot.raw(), &mut entry) } != 0;
    while more {
        found.push(Entry {
            pid: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            name: from_wide(&entry.szExeFile).to_string_lossy().into_owned(),
        });
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.raw(), &mut entry) } != 0;
    }
    found
}

/// The console hosts a pseudoconsole runs: under a session's daemon, and
/// never what a person ran.
pub fn is_console_host(name: &str) -> bool {
    name.eq_ignore_ascii_case("conhost.exe") || name.eq_ignore_ascii_case("openconsole.exe")
}

/// The children of `parent` in `all`, oldest first. A pid Windows reused
/// for a process started after the parent died would look like a child; it
/// is told apart by being older than its supposed parent.
pub fn children(all: &[Entry], parent: u32) -> Vec<Entry> {
    let born = created(parent);
    let mut children: Vec<(u64, Entry)> = all
        .iter()
        .filter(|entry| entry.parent == parent && entry.pid != parent)
        .filter_map(|entry| {
            let at = created(entry.pid)?;
            born.is_none_or(|born| at >= born).then(|| (at, entry.clone()))
        })
        .collect();
    children.sort_by_key(|(at, _)| *at);
    children.into_iter().map(|(_, entry)| entry).collect()
}

/// When the process started, in 100 ns since 1601.
pub fn created(pid: u32) -> Option<u64> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut creation, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: a handle we own, four FILETIMEs to fill.
    let ok = unsafe { GetProcessTimes(process.raw(), &mut creation, &mut exit, &mut kernel, &mut user) } != 0;
    ok.then(|| (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
}

fn open(pid: u32, access: u32) -> Option<Handle> {
    // SAFETY: a plain call; the handle is owned right after.
    Handle::checked(unsafe { OpenProcess(access, 0, pid) }).ok()
}

/// The full path of the program `pid` runs.
pub fn image(pid: u32) -> Option<PathBuf> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buffer = vec![0u16; 32 * 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: a handle we own and a buffer of the length given.
    let ok = unsafe { QueryFullProcessImageNameW(process.raw(), PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..len as usize])))
}

/// The command line `pid` was started with, as one string, its program
/// named as a person types it: `sleep 30`, not
/// `"C:\Program Files\Git\usr\bin\sleep.exe" 30`.
pub fn command_line(pid: u32) -> Option<String> {
    read_parameter(pid, COMMAND_LINE).map(|line| as_typed(&line.to_string_lossy()))
}

/// The command line `pid` was started with, exactly as it was given: for
/// finding a process by a path among its arguments.
pub fn full_command_line(pid: u32) -> Option<String> {
    read_parameter(pid, COMMAND_LINE).map(|line| line.to_string_lossy().into_owned())
}

fn as_typed(line: &str) -> String {
    let line = line.trim_start();
    let (program, rest) = match line.strip_prefix('"') {
        Some(quoted) => match quoted.split_once('"') {
            Some((program, rest)) => (program, rest),
            None => (quoted, ""),
        },
        None => line.split_once([' ', '\t']).unwrap_or((line, "")),
    };
    let name = program.rsplit(['\\', '/']).next().unwrap_or(program);
    let name = match name.rsplit_once('.') {
        Some((stem, ext)) if ["exe", "com", "bat", "cmd"].iter().any(|known| ext.eq_ignore_ascii_case(known)) => stem,
        _ => name,
    };
    let rest = rest.trim();
    if rest.is_empty() { name.to_string() } else { format!("{name} {rest}") }
}

/// A Git for Windows launcher: `bin\sh.exe`, `bin\bash.exe`, `git-bash.exe`
/// start the real shell in `usr\bin` and wait for it. Looked through, as if
/// the shell had been started directly.
pub fn is_launcher(image: &std::path::Path) -> bool {
    let text = image.to_string_lossy().to_ascii_lowercase();
    text.ends_with("\\git\\bin\\sh.exe") || text.ends_with("\\git\\bin\\bash.exe") || text.ends_with("\\git-bash.exe")
}

/// The folder `pid` is in now. PowerShell's `Set-Location` does not move
/// it — the folder of a PowerShell session comes from its integration.
pub fn cwd(pid: u32) -> Option<PathBuf> {
    // MSYS and Cygwin set it in the `\\?\` form.
    let mut dir = crate::system::simplified(PathBuf::from(read_parameter(pid, CURRENT_DIRECTORY)?));
    // Stored with its trailing backslash, `C:\Users\ada\`.
    if dir.as_os_str().len() > 3 && dir.to_string_lossy().ends_with('\\') {
        let text = dir.to_string_lossy();
        dir = PathBuf::from(text.trim_end_matches('\\'));
    }
    Some(dir)
}

/// The value of `name` in the environment `pid` runs with. What a shell's
/// children inherit, whoever their parent turns out to be: a program Git
/// Bash runs is no child of bash by Windows' count — MSYS's `exec` starts it
/// from a process that then ends — and the variables molf put into the
/// session are how it is found again (as herdr finds its panes').
pub fn env_var(pid: u32, name: &str) -> Option<String> {
    let process = open(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;
    let parameters = parameters_address(&process)?;
    let mut pointer = [0u8; 8];
    read_memory(&process, parameters + ENVIRONMENT, &mut pointer)?;
    let mut at = usize::from_le_bytes(pointer);
    if at == 0 {
        return None;
    }
    // A page at a time, to the end of the block: reading past the block
    // could reach unmapped memory.
    let mut units: Vec<u16> = Vec::new();
    let mut page = vec![0u8; 4096 - at % 4096];
    loop {
        read_memory(&process, at, &mut page)?;
        units.extend(page.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])));
        if units.windows(2).any(|pair| pair == [0, 0]) || units.len() > 512 * 1024 {
            break;
        }
        at += page.len();
        page = vec![0u8; 4096];
    }
    let prefix: Vec<u16> = format!("{name}=").encode_utf16().collect();
    units.split(|&unit| unit == 0).take_while(|entry| !entry.is_empty()).find_map(|entry| {
        let head = entry.get(..prefix.len())?;
        let matches = head.iter().zip(&prefix).all(|(a, b)| {
            let lower = |c: u16| if (b'A' as u16..=b'Z' as u16).contains(&c) { c + 32 } else { c };
            lower(*a) == lower(*b)
        });
        matches.then(|| String::from_utf16_lossy(&entry[prefix.len()..]))
    })
}

/// Every process attached to the console `member` is attached to: the
/// processes of one pseudoconsole, which is one session — what a terminal's
/// process list is on Unix. Needs this process to have no console of its
/// own, which the daemon has not (it is started detached); `None` in one
/// that has. While attached, Ctrl+C and Ctrl+Break of that console are not
/// ours, and no process may be started — it would inherit the console — so
/// the caller holds whatever lock its starts take.
pub fn console_processes(member: u32) -> Option<Vec<u32>> {
    use windows_sys::Win32::System::Console::{
        AttachConsole, CTRL_BREAK_EVENT, CTRL_C_EVENT, FreeConsole, GetConsoleProcessList, SetConsoleCtrlHandler,
    };
    unsafe extern "system" fn not_ours(kind: u32) -> i32 {
        i32::from(kind == CTRL_C_EVENT || kind == CTRL_BREAK_EVENT)
    }
    static HANDLER: std::sync::Once = std::sync::Once::new();
    // SAFETY: a handler that only answers; unlike ignoring Ctrl+C by flag,
    // a handler is not inherited by what this process starts.
    HANDLER.call_once(|| unsafe {
        SetConsoleCtrlHandler(Some(not_ours), 1);
    });
    // SAFETY: plain calls on this process's console state, undone below. A
    // process with a console of its own cannot attach to another: None.
    unsafe {
        if AttachConsole(member) == 0 {
            return None;
        }
        let mut pids = vec![0u32; 256];
        let count = GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) as usize;
        FreeConsole();
        (count > 0 && count <= pids.len()).then(|| {
            pids.truncate(count);
            pids
        })
    }
}

/// Where in `RTL_USER_PROCESS_PARAMETERS` a `UNICODE_STRING` lies, x86_64,
/// and the environment block's pointer after them.
const CURRENT_DIRECTORY: usize = 0x38;
const COMMAND_LINE: usize = 0x70;
const ENVIRONMENT: usize = 0x80;
/// `PEB.ProcessParameters`, x86_64.
const PROCESS_PARAMETERS: usize = 0x20;

fn parameters_address(process: &Handle) -> Option<usize> {
    use windows_sys::{
        Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation},
        Win32::System::Threading::PROCESS_BASIC_INFORMATION,
    };
    let mut basic: PROCESS_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let mut len = 0u32;
    // SAFETY: a handle we own and a buffer of the size given.
    let status = unsafe {
        NtQueryInformationProcess(
            process.raw(),
            ProcessBasicInformation,
            (&mut basic as *mut PROCESS_BASIC_INFORMATION).cast(),
            std::mem::size_of::<PROCESS_BASIC_INFORMATION>() as u32,
            &mut len,
        )
    };
    if status < 0 || basic.PebBaseAddress.is_null() {
        return None;
    }
    let mut pointer = [0u8; 8];
    read_memory(process, basic.PebBaseAddress as usize + PROCESS_PARAMETERS, &mut pointer)?;
    Some(usize::from_le_bytes(pointer))
}

/// Another process's memory into `buffer`, whole or not at all: a failed or
/// short read is an answer of None, never a fault here.
fn read_memory(process: &Handle, address: usize, buffer: &mut [u8]) -> Option<()> {
    let mut done = 0usize;
    // SAFETY: reads into a buffer we own, of its length.
    let ok = unsafe {
        ReadProcessMemory(process.raw(), address as *const _, buffer.as_mut_ptr().cast(), buffer.len(), &mut done)
    };
    (ok != 0 && done == buffer.len()).then_some(())
}

fn read_parameter(pid: u32, offset: usize) -> Option<OsString> {
    let process = open(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;
    let parameters = parameters_address(&process)?;
    // UNICODE_STRING: Length (u16, bytes), MaximumLength (u16), padding,
    // Buffer (pointer).
    let mut string = [0u8; 16];
    read_memory(&process, parameters + offset, &mut string)?;
    let bytes = u16::from_le_bytes([string[0], string[1]]) as usize;
    let buffer = usize::from_le_bytes(string[8..16].try_into().ok()?);
    if bytes == 0 || buffer == 0 || bytes > 64 * 1024 {
        return None;
    }
    let mut text = vec![0u8; bytes];
    read_memory(&process, buffer, &mut text)?;
    let wide: Vec<u16> = text.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    Some(OsString::from_wide(&wide))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_is_shown_as_typed() {
        assert_eq!(as_typed(r#""C:\Program Files\Git\usr\bin\sleep.exe" 30"#), "sleep 30");
        assert_eq!(as_typed(r"C:\Windows\system32\PING.EXE -n 30 127.0.0.1"), "PING -n 30 127.0.0.1");
        assert_eq!(as_typed("node"), "node");
        assert_eq!(as_typed(r#""C:\x y\claude""#), "claude");
        assert_eq!(as_typed("npm.cmd run dev"), "npm run dev");
    }

    #[test]
    fn a_child_s_environment_is_read() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "ping -n 10 127.0.0.1 >nul"])
            .env("MOLF_PROBE_VAR", "probe value")
            .spawn()
            .unwrap();
        let found = env_var(child.id(), "molf_probe_var");
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(found.as_deref(), Some("probe value"));
    }
}
