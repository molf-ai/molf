//! The person's shell: which one, and the `PATH` it would give a terminal.

/// The login shell from the password database, then `$SHELL`, then `/bin/sh`.
///
/// Not `$SHELL` first, the way most terminals do it: `nix develop` exports
/// `SHELL` pointing at nixpkgs' plain `bash`, which is built **without
/// readline** — the prompt shows `\[` `\]` literally, `^L` does nothing and
/// input runs in canonical mode. The password entry is what the user chose.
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

/// The `PATH` an interactive login shell ends up with, which is where
/// `.zshrc` puts `~/.local/bin` and Homebrew. An app opened from the Dock
/// has only the system's. Between markers, so that whatever the shell's
/// startup prints does not end up in it; `None` after `wait` without an
/// answer, or when the shell says nothing.
pub fn login_path(wait: std::time::Duration) -> Option<String> {
    const MARK: &str = "\u{1f}molf-path\u{1f}";
    let mut child = std::process::Command::new(login_shell())
        .args(["-i", "-l", "-c", &format!("printf '%s%s%s' '{MARK}' \"$PATH\" '{MARK}'")])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + wait;
    while child.try_wait().ok()?.is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut output = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut output).ok()?;
    let path = output.split(MARK).nth(1)?;
    (!path.is_empty()).then(|| path.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_login_shell_answers_with_a_path_that_has_the_system_s_in_it() {
        let path = super::login_path(std::time::Duration::from_secs(20)).expect("a PATH");
        assert!(path.split(':').any(|dir| dir == "/usr/bin"), "{path}");
    }
}
