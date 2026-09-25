//! This machine's name, and whether a host named in an address is this
//! machine. A shell over ssh reports its folder, and `ls --hyperlink` its
//! files, as `file://host/path`: a path on another host is not a path here,
//! whatever lies at the same path on this machine.

use std::sync::OnceLock;

/// The name `gethostname(2)` gives, asked once: it does not change under a
/// running process in any way molf could act on. Empty if the call fails —
/// then only an empty host and `localhost` are this machine.
pub fn name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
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

/// Whether `host`, as written in an address, is this machine.
pub fn is_this_machine(host: &str) -> bool {
    names(host, name())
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
        assert!(is_this_machine(name()));
    }
}
