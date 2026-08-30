//! The module boundary: two functions out, not a single import in.
//!
//! All communication with the host is JSON bytes through linear memory. The
//! host allocates room with a `molf_alloc` call, puts the event there and
//! calls `molf_handle`; back out goes a packed "pointer, length" pair for the
//! answer buffer.
//!
//! The module has no imports whatsoever — no files, no time, no network. Not
//! because they are forbidden but because there is nowhere to get them from:
//! everything the plugin needs from outside it asks for as an effect.

use std::cell::RefCell;

use molf_contract::{Event, Response};

thread_local! {
    /// The answer buffer. It lives between calls, because the host reads it
    /// only after `molf_handle` has returned.
    static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Allocate room for an event.
///
/// # Safety
/// Only the host calls this, immediately before `molf_handle`.
#[unsafe(no_mangle)]
pub extern "C" fn molf_alloc(len: u32) -> u32 {
    let mut buf = Vec::<u8>::with_capacity(len as usize);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr as u32
}

/// Parse the event, update the state, hand back the answer.
///
/// # Safety
/// `ptr`/`len` are what `molf_alloc` returned, and exactly the length that was
/// written.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn molf_handle(ptr: u32, len: u32) -> u64 {
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let event: Event = match serde_json::from_slice(bytes) {
        Ok(e) => e,
        // Parsing the event is the only place where the plugin may stay
        // silent: answering a message it does not understand is more
        // dangerous than not answering at all.
        Err(_) => return 0,
    };

    let response: Response = crate::app::handle(event);
    let encoded = match serde_json::to_vec(&response) {
        Ok(v) => v,
        Err(_) => return 0,
    };

    OUT.with(|out| {
        let mut out = out.borrow_mut();
        *out = encoded;
        ((out.as_ptr() as u64) << 32) | (out.len() as u64)
    })
}
