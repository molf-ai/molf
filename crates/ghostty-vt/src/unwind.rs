//! A panic that ends where it began.
//!
//! The daemon ends on any panic (`molf_server::abort_on_panic`): a lock
//! left poisoned or a helper thread gone is a daemon that serves nobody. Its
//! hook runs before anything unwinds, so `catch_unwind` alone catches nothing
//! there — the process is gone first. A few places run a decoder or an
//! encoder over bytes a program in a terminal chose, and a panic in those
//! must cost one picture and not every terminal: they run inside
//! [`contained`], and the hook asks [`panic_is_contained`] before it ends the
//! process.
//!
//! It lives here because the PNG decoder the engine calls (`kitty`) is the
//! first of those places and this crate is under every other.

use std::cell::Cell;

thread_local! {
    /// How many [`contained`] calls this thread is inside of.
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Runs `run`; `None` if it panicked. The panic is still reported by the
/// process's hook, and unwinds no further than here.
///
/// Only for work that can be dropped half done, since whoever comes after
/// carries on as if it had only failed: `run` should leave nothing shared
/// half written. A lock it held is left poisoned, and the next to take it
/// panics outside of this — the process's end after all, only later. A
/// thread it starts is not covered.
pub fn contained<R>(run: impl FnOnce() -> R) -> Option<R> {
    DEPTH.with(|depth| depth.set(depth.get() + 1));
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
    DEPTH.with(|depth| depth.set(depth.get() - 1));
    outcome.ok()
}

/// Whether a panic on this thread, now, stops at a [`contained`]: for a
/// panic hook that would end the process otherwise. `false` on a thread that
/// is being taken down, where nothing is contained any more.
pub fn panic_is_contained() -> bool {
    DEPTH.try_with(|depth| depth.get() > 0).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_inside_is_none_and_the_thread_goes_on() {
        assert!(!panic_is_contained());
        assert_eq!(contained(|| 7), Some(7));
        let inside = contained(|| {
            assert!(panic_is_contained());
            // One inside another: the inner one ending leaves the outer.
            assert_eq!(contained(|| -> u8 { panic!("the inner one") }), None);
            assert!(panic_is_contained());
            panic!("the outer one")
        });
        assert_eq!(inside, None::<()>);
        assert!(!panic_is_contained(), "counted back down after a panic");
    }
}
