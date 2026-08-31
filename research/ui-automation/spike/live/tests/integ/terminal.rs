//! A process running inside a tab.
//!
//! This is the case the whole product is about: a tab holds an agent, the
//! agent writes to a terminal, and a test has to see what it wrote. The
//! question underneath is narrower and worth answering directly — does the
//! process get a *terminal*, or just a pipe with our decorations.

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::integ::{self as h, AppUnderTest};

    #[test]
    fn a_process_in_a_tab_gets_a_real_terminal() {
        // `tty` prints the terminal device or "not a tty"; `stty size` prints
        // the window size the process was given. Both answer questions a pipe
        // cannot.
        let app = AppUnderTest::launch_with(&[(
            "MOLF_DEMO_RUN",
            "tty; stty size; echo READY; sleep 60",
        )]);

        h::wait_for(&app, "[name='READY']", Duration::from_secs(10));

        let device = h::wait_for(&app, "[name^='/dev/pts/']", Duration::from_secs(2));
        println!("the process was given {}", device[0]);

        let size = h::wait_for(&app, "[name='24 80']", Duration::from_secs(2));
        println!("and a window of {} (rows, columns)", size[0]);
    }

    #[test]
    fn what_the_process_prints_is_readable_from_outside() {
        let app = AppUnderTest::launch_with(&[(
            "MOLF_DEMO_RUN",
            "echo 'error: the build failed'; echo 'hint: run cargo check'; sleep 60",
        )]);

        // Exactly what a test of an agent session would do: wait for a line and
        // read it back, without knowing anything about our internals.
        let lines = h::wait_for(&app, "[name*='the build failed']", Duration::from_secs(10));
        assert_eq!(lines[0], "error: the build failed");

        h::wait_for(&app, "[name*='cargo check']", Duration::from_secs(2));
    }
}
