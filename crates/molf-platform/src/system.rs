//! This machine's name, its user's home, login shell and listed shells, and
//! whether a host named in an address is this machine. A shell over ssh
//! and `ls --hyperlink` its files, as `file://host/path`: a path on another
//! host is not a path here, whatever lies at the same path on this machine.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The name `gethostname(2)` gives, asked once: it does not change under a
/// running process in any way molf could act on. Empty if the call fails —
/// then only an empty host and `localhost` are this machine.
pub fn hostname() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    #[cfg(windows)]
    return NAME.get_or_init(|| {
        use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};
        let mut buffer = [0u16; 256];
        let mut len = buffer.len() as u32;
        // SAFETY: the buffer and its length are ours.
        if unsafe { GetComputerNameExW(ComputerNameDnsHostname, buffer.as_mut_ptr(), &mut len) } == 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buffer[..len as usize])
    });
    #[cfg(unix)]
    NAME.get_or_init(|| {
        let mut buffer = [0u8; 256];
        let rc = unsafe { libc::gethostname(buffer.as_mut_ptr() as *mut libc::c_char, buffer.len()) };
        if rc != 0 {
            return String::new();
        }
        let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
        String::from_utf8_lossy(&buffer[..end]).into_owned()
    })
}

/// The login shell from the password database, then `$SHELL`, then `/bin/sh`.
///
/// Not `$SHELL` first, the way most terminals do it: `nix develop` exports
/// `SHELL` pointing at nixpkgs' plain `bash`, which is built **without
/// readline** — the prompt shows `\[` `\]` literally, `^L` does nothing and
/// input runs in canonical mode. The password entry is what the user chose.
///
/// Windows has neither, and `SHELL` is not read there (as VS Code and Zed
/// do not): PowerShell 7, then Windows PowerShell, then `%COMSPEC%`
/// (spec/windows.md, slice 2).
#[cfg(windows)]
pub fn login_shell() -> String {
    windows_shells().into_iter().next().unwrap_or_else(|| "cmd.exe".to_string())
}

/// The shells a Windows machine has, in the order molf prefers them: what
/// `login_shell` picks first, and what the menu offers.
#[cfg(windows)]
fn windows_shells() -> Vec<String> {
    let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
    let program_files =
        std::env::var_os("ProgramFiles").map_or_else(|| PathBuf::from("C:\\Program Files"), PathBuf::from);
    let on_path = |name: &str| {
        std::env::var_os("PATH")
            .into_iter()
            .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
    };
    let comspec = std::env::var_os("COMSPEC").map(PathBuf::from);
    let candidates = [
        on_path("pwsh.exe").or_else(|| Some(program_files.join("PowerShell").join("7").join("pwsh.exe"))),
        Some(system.join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe")),
        comspec.or_else(|| Some(system.join("System32").join("cmd.exe"))),
        Some(program_files.join("Git").join("bin").join("bash.exe")),
    ];
    let mut shells: Vec<String> = Vec::new();
    for shell in candidates.into_iter().flatten().filter(|path| path.is_file()) {
        let shell = shell.to_string_lossy().into_owned();
        if !shells.iter().any(|seen| seen.eq_ignore_ascii_case(&shell)) {
            shells.push(shell);
        }
    }
    shells
}

#[cfg(unix)]
pub fn login_shell() -> String {
    let mut buffer = vec![0u8; 16 * 1024];
    let mut passwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut passwd,
            buffer.as_mut_ptr() as *mut libc::c_char,
            buffer.len(),
            &mut result,
        )
    };
    if rc == 0 && !result.is_null() && !passwd.pw_shell.is_null() {
        let shell = unsafe { std::ffi::CStr::from_ptr(passwd.pw_shell) }.to_string_lossy().into_owned();
        if !shell.is_empty() && std::path::Path::new(&shell).exists() {
            return shell;
        }
    }
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".to_string())
}

/// The shells `/etc/shells` lists, one entry per program; none if the file
/// cannot be read. On Windows, the shells it has (`windows_shells`).
#[cfg(windows)]
pub fn shells() -> Vec<String> {
    windows_shells()
}

#[cfg(unix)]
pub fn shells() -> Vec<String> {
    distinct_shells(&std::fs::read_to_string("/etc/shells").unwrap_or_default(), |path| {
        std::fs::canonicalize(path).ok()
    })
}

/// The listed shells, one entry per program. NixOS lists every shell twice,
/// once under `/run/current-system` and once by its store path, and the
/// store paths are too long for the menu. Two entries are one program when
/// they lead to the same file under the same name: the name counts because
/// `sh` and `bash` are one binary that behaves differently by `argv[0]`.
/// The shortest path of a program wins, whatever the order of the file: it
/// fits the menu, and on NixOS it is the one that outlives a garbage
/// collection. Programs keep the order of their first line.
#[cfg_attr(windows, allow(dead_code))]
fn distinct_shells(text: &str, resolve: impl Fn(&str) -> Option<PathBuf>) -> Vec<String> {
    let mut programs: Vec<((PathBuf, std::ffi::OsString), &str)> = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| line.starts_with('/')) {
        let Some(target) = resolve(line) else { continue };
        let Some(name) = Path::new(line).file_name() else { continue };
        let key = (target, name.to_os_string());
        match programs.iter_mut().find(|(seen, _)| *seen == key) {
            Some((_, path)) if line.len() < path.len() => *path = line,
            Some(_) => {}
            None => programs.push((key, line)),
        }
    }
    programs.into_iter().map(|(_, path)| path.to_string()).collect()
}

/// The home of this process, canonical as a session's folder is: what `~`
/// stands for when a folder is shown. `None` without `HOME`, or with one
/// that is not there. On Windows, the profile folder.
pub fn home() -> Option<PathBuf> {
    #[cfg(windows)]
    let home = crate::windows::known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_Profile)?;
    #[cfg(unix)]
    let home = std::env::var_os("HOME")?;
    canonical(home).ok()
}

/// `fs::canonicalize`, as a person would write the path. On Windows that
/// call answers in the `\\?\` form — `\\?\C:\Users\ada` — which no shell,
/// editor or `cd` shows; for a path on a drive letter or a share the prefix
/// is dropped, as Rust's own `dunce` does. A path that needs the prefix
/// (longer than `MAX_PATH`, a reserved name) keeps it.
pub fn canonical(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    #[cfg(windows)]
    return Ok(simplified(path));
    #[cfg(unix)]
    Ok(path)
}

/// `path` without the `\\?\` prefix where it needs none (see `canonical`).
#[cfg(any(windows, test))]
pub fn simplified(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    let plain = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        return path;
    };
    let reserved = ["CON", "PRN", "AUX", "NUL", "COM", "LPT"];
    let fits = plain.len() < 260
        && !plain.split(['\\', '/']).any(|part| {
            let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
            reserved.iter().any(|name| {
                stem == *name
                    || (stem.len() == 4 && stem.starts_with(name) && stem.ends_with(|c: char| c.is_ascii_digit()))
            }) || part.ends_with(['.', ' '])
        });
    if fits { PathBuf::from(plain) } else { path }
}

/// The program `name` in `dir`, as a shell would run it: on Unix the file of
/// that name when it is executable; on Windows the first of the names
/// `PATHEXT` allows — `claude.exe`, then the `claude.cmd` npm writes — that
/// is a file, in `cmd.exe`'s order.
pub fn program_in(dir: &Path, name: &str) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join(name);
        std::fs::metadata(&path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .then_some(path)
    }
    #[cfg(windows)]
    {
        let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        extensions
            .split(';')
            .filter(|ext| !ext.is_empty())
            .map(|ext| dir.join(format!("{name}{}", ext.to_ascii_lowercase())))
            .find(|path| path.is_file())
    }
}

/// The person's environment as a new logon would have it, read from the
/// registry now, not inherited (D266): what a person installs while the
/// daemon runs is there. The process's own when Windows will not make one.
#[cfg(windows)]
pub fn logon_environment() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::{
        Foundation::HANDLE,
        Security::{TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY},
        System::{
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: our own process's token, opened to query and closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE, &mut token) }
        == 0
    {
        return std::env::vars_os().collect();
    }
    let token = crate::windows::Handle(token);
    let mut block: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: an out pointer for a block userenv allocates and we destroy.
    if unsafe { CreateEnvironmentBlock(&mut block, token.raw(), 0) } == 0 || block.is_null() {
        return std::env::vars_os().collect();
    }
    let mut env = Vec::new();
    let mut at = block as *const u16;
    // SAFETY: a block of NUL-terminated strings ending with an empty one.
    unsafe {
        loop {
            let len = (0..).take_while(|&i| *at.add(i) != 0).count();
            if len == 0 {
                break;
            }
            let entry = OsString::from_wide(std::slice::from_raw_parts(at, len));
            // A name may begin with `=` (`=C:`); the first `=` after the
            // first character ends it.
            let text = entry.to_string_lossy().into_owned();
            if let Some(split) = text[1..].find('=').map(|i| i + 1) {
                env.push((OsString::from(&text[..split]), OsString::from(&text[split + 1..])));
            }
            at = at.add(len + 1);
        }
        DestroyEnvironmentBlock(block);
    }
    env
}

/// Whether `host`, as written in an address, is this machine.
pub fn is_this_machine(host: &str) -> bool {
    names(host, hostname())
}

/// The rule, apart from the name it is checked against: no host, `localhost`
/// or the machine's own name, in any case.
pub fn names(host: &str, machine: &str) -> bool {
    host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || (!machine.is_empty() && host.eq_ignore_ascii_case(machine))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_verbatim_prefix_goes_where_the_path_needs_none() {
        assert_eq!(simplified(PathBuf::from(r"\\?\C:\Users\ada")), PathBuf::from(r"C:\Users\ada"));
        assert_eq!(simplified(PathBuf::from(r"\\?\UNC\server\share\x")), PathBuf::from(r"\\server\share\x"));
        assert_eq!(simplified(PathBuf::from(r"\\?\C:\dir\con.txt")), PathBuf::from(r"\\?\C:\dir\con.txt"));
        assert_eq!(simplified(PathBuf::from(r"\\?\C:\Comp\com1")), PathBuf::from(r"\\?\C:\Comp\com1"));
        assert_eq!(simplified(PathBuf::from(r"\\?\C:\Comp")), PathBuf::from(r"C:\Comp"));
        assert_eq!(simplified(PathBuf::from("/home/ada")), PathBuf::from("/home/ada"));
    }

    #[test]
    fn only_no_host_localhost_and_the_own_name_are_this_machine() {
        assert!(names("", "desk"));
        assert!(names("localhost", "desk"));
        assert!(names("LocalHost", "desk"));
        assert!(names("DESK", "desk"));
        assert!(!names("server", "desk"));
        assert!(!names("server", ""), "an unknown own name matches nothing");
    }

    #[test]
    fn the_own_name_is_this_machine() {
        assert!(is_this_machine(hostname()));
    }

    fn resolve(path: &str) -> Option<PathBuf> {
        match path {
            "/gone/fish" => None,
            p if p.ends_with("zsh") => Some("/nix/store/npyxhaz89j3cj2lqnh01c36m1i3amahp-zsh-5.9.1/bin/zsh".into()),
            _ => Some("/nix/store/bp3vb652rrh4jnxpnzy33pgwhv6ihr7i-bash-interactive-5.3p9/bin/bash".into()),
        }
    }

    #[test]
    fn a_shell_listed_twice_under_two_paths_is_offered_once() {
        let text = "\
# comment
/run/current-system/sw/bin/zsh
/nix/store/npyxhaz89j3cj2lqnh01c36m1i3amahp-zsh-5.9.1/bin/zsh
/run/current-system/sw/bin/bash
/run/current-system/sw/bin/sh
/nix/store/bp3vb652rrh4jnxpnzy33pgwhv6ihr7i-bash-interactive-5.3p9/bin/bash
/nix/store/bp3vb652rrh4jnxpnzy33pgwhv6ihr7i-bash-interactive-5.3p9/bin/sh
/bin/sh
/gone/fish
";
        assert_eq!(
            distinct_shells(text, resolve),
            ["/run/current-system/sw/bin/zsh", "/run/current-system/sw/bin/bash", "/bin/sh"],
        );
    }

    #[test]
    fn the_short_path_wins_even_when_the_store_path_comes_first() {
        let text = "/nix/store/npyxhaz89j3cj2lqnh01c36m1i3amahp-zsh-5.9.1/bin/zsh\n/run/current-system/sw/bin/zsh\n";
        assert_eq!(distinct_shells(text, resolve), ["/run/current-system/sw/bin/zsh"]);
    }
}
