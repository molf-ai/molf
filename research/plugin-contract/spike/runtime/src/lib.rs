//! The runtime: everything that knows about plugins and nothing about
//! drawing.
//!
//! There is not a single line in this crate that depends on GPUI. That is how
//! we check that the contract really is a contract and that supervision of a
//! plugin is not propped up by window details: everything here is covered by
//! ordinary tests without opening a window.

pub mod clock;
pub mod envelope;
pub mod handle;
pub mod port;
pub mod registry;
pub mod supervisor;
pub mod watchdog;

pub use clock::{Clock, SystemClock, TestClock};
pub use envelope::{Envelope, EventId, Health, Update};
pub use handle::{PluginHandle, Stats};
pub use port::{Interrupter, Port, PortError};
pub use registry::{CommandSlot, Consent, Installed, Registry, ViewSlot};
pub use supervisor::{spawn, spawn_with_clock};
pub use watchdog::Watchdog;

/// The executor for the "run a program" request, with the permission check.
///
/// The host checks the permission, and it checks it by program name rather
/// than by command string: a string can be composed to look like one thing and
/// run another. The run itself happens on the plugin's thread, not on the
/// window thread — which is why a slow `git` on a cold cache does not turn
/// into a frozen window.
pub fn make_runner(
    allowed: Vec<String>,
    cwd: std::path::PathBuf,
) -> impl FnMut(&str, &[String]) -> (i32, String, String) + Send + 'static {
    move |program: &str, args: &[String]| {
        if !allowed.iter().any(|p| p == program) {
            return (-1, String::new(), format!("no permission to run \"{program}\""));
        }
        // No `current_dir`, and that is not a detail. With it the standard
        // library is forced to `fork`, and a `fork` from a process with a huge
        // address space (a window on the GPU has several gigabytes of virtual
        // memory) copies the page tables and **freezes the whole process** for
        // hundreds of milliseconds. Measured: three git commands cost ~900 ms,
        // during which even the snapshot delivery thread never woke up.
        //
        // The working directory is passed through the environment instead:
        // `git` understands `GIT_DIR`/`GIT_WORK_TREE`, and for other programs
        // the calling code passes it in the arguments.
        let mut command = std::process::Command::new(program);
        command.args(args);
        if program == "git" {
            command.env("GIT_DIR", cwd.join(".git"));
            command.env("GIT_WORK_TREE", &cwd);
        }
        let started = std::time::Instant::now();
        let result = command.output();
        let took = started.elapsed();
        if took > std::time::Duration::from_millis(50) {
            eprintln!(
                "spawning {program}: {:.0} ms",
                took.as_secs_f64() * 1000.0
            );
        }
        match result {
            Ok(out) => (
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ),
            Err(e) => (-1, String::new(), e.to_string()),
        }
    }
}
