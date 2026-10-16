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

/// The command line `pid` was started with, as one string.
pub fn command_line(pid: u32) -> Option<String> {
    read_parameter(pid, COMMAND_LINE).map(|line| line.to_string_lossy().into_owned())
}

/// The folder `pid` is in now. PowerShell's `Set-Location` does not move
/// it — the folder of a PowerShell session comes from its integration.
pub fn cwd(pid: u32) -> Option<PathBuf> {
    let mut dir = PathBuf::from(read_parameter(pid, CURRENT_DIRECTORY)?);
    // Stored with its trailing backslash, `C:\Users\ada\`.
    if dir.as_os_str().len() > 3 && dir.to_string_lossy().ends_with('\\') {
        let text = dir.to_string_lossy();
        dir = PathBuf::from(text.trim_end_matches('\\'));
    }
    Some(dir)
}

/// Where in `RTL_USER_PROCESS_PARAMETERS` a `UNICODE_STRING` lies, x86_64.
const CURRENT_DIRECTORY: usize = 0x38;
const COMMAND_LINE: usize = 0x70;
/// `PEB.ProcessParameters`, x86_64.
const PROCESS_PARAMETERS: usize = 0x20;

fn read_parameter(pid: u32, offset: usize) -> Option<OsString> {
    use windows_sys::{
        Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation},
        Win32::System::Threading::PROCESS_BASIC_INFORMATION,
    };
    let process = open(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;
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
    let read = |address: usize, buffer: &mut [u8]| -> Option<()> {
        let mut done = 0usize;
        // SAFETY: reads another process's memory into a buffer we own; a
        // failed or short read is an answer of None, never a fault here.
        let ok = unsafe {
            ReadProcessMemory(process.raw(), address as *const _, buffer.as_mut_ptr().cast(), buffer.len(), &mut done)
        };
        (ok != 0 && done == buffer.len()).then_some(())
    };
    let mut pointer = [0u8; 8];
    read(basic.PebBaseAddress as usize + PROCESS_PARAMETERS, &mut pointer)?;
    let parameters = usize::from_le_bytes(pointer);
    // UNICODE_STRING: Length (u16, bytes), MaximumLength (u16), padding,
    // Buffer (pointer).
    let mut string = [0u8; 16];
    read(parameters + offset, &mut string)?;
    let bytes = u16::from_le_bytes([string[0], string[1]]) as usize;
    let buffer = usize::from_le_bytes(string[8..16].try_into().ok()?);
    if bytes == 0 || buffer == 0 || bytes > 64 * 1024 {
        return None;
    }
    let mut text = vec![0u8; bytes];
    read(buffer, &mut text)?;
    let wide: Vec<u16> = text.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    Some(OsString::from_wide(&wide))
}
