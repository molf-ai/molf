//! Tests only, shared by this crate's shim tests and `molf-server`'s end-to-end
//! tests (which include this file by path, having no other way to reach a
//! test helper of another crate).
//!
//! Those tests exec a script microseconds after it was written while their
//! neighbours fork, which is the one way to meet `ETXTBSY` (see
//! `molf_platform::install::write_if_changed`). It says nothing about the
//! shim, so it is waited out.

use std::process::{Command, Output};

pub(crate) fn output_once_the_file_is_free(command: &mut Command) -> Output {
    loop {
        match command.output() {
            // Busy for a shell that was asked to run it…
            Ok(output) if String::from_utf8_lossy(&output.stderr).contains("Text file busy") => {}
            Ok(output) => return output,
            // …and busy for us.
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {}
            Err(error) => panic!("{error}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
