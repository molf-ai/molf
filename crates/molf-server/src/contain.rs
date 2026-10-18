//! Work whose panic ends the work and not the daemon (D343).
//!
//! Every other panic still ends the daemon (`abort_on_panic`): unwinding
//! through the hub's locks would leave them poisoned, and the daemon would
//! accept connections and serve none. The work run here is a look or an
//! answer off to the side — git for one call, `/proc` or `lsof` for the
//! ports, a transcript, the usage service's answer — reading what other
//! programs wrote, which is where an unforeseen shape turns up first. It
//! takes no lock of the hub across what may panic, or one only it takes; a
//! panic in it is a defect said in the log and an answer that says the
//! work failed, while every session goes on.

use std::{
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
};

thread_local! {
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread runs contained work now: the panic hook lets such
/// a panic unwind to [`contain`] instead of ending the process.
pub fn inside() -> bool {
    INSIDE.with(Cell::get)
}

/// `work`, or `None` when it panicked — said in the log with `what`.
pub fn contain<T>(what: &'static str, work: impl FnOnce() -> T) -> Option<T> {
    let outer = INSIDE.with(|inside| inside.replace(true));
    let result = catch_unwind(AssertUnwindSafe(work));
    INSIDE.with(|inside| inside.set(outer));
    match result {
        Ok(value) => Some(value),
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("no message");
            tracing::error!(work = what, "panicked; the work ended, the daemon goes on: {message}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_inside_ends_only_the_work() {
        assert!(!inside());
        assert_eq!(contain("test", || 7), Some(7));
        let ended: Option<u8> = contain("test", || panic!("an unforeseen shape"));
        assert_eq!(ended, None);
        assert!(!inside(), "outside again after the panic");
    }

    #[test]
    fn the_hook_sees_the_work_as_contained_while_it_runs() {
        assert_eq!(contain("outer", || (inside(), contain("inner", inside), inside())), Some((true, Some(true), true)));
        assert!(!inside());
    }
}
