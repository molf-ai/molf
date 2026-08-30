//! A fixture: a plugin that hangs.
//!
//! It is needed so that supervision is checked against a real hang rather than
//! against a `sleep` call, which the runtime may account for differently. What
//! is here is an honest infinite computation: it can only be stopped by the
//! runtime's own means.

#[unsafe(no_mangle)]
pub extern "C" fn molf_alloc(len: u32) -> u32 {
    let mut buf = Vec::<u8>::with_capacity(len as usize);
    let ptr = buf.as_mut_ptr();
    core::mem::forget(buf);
    ptr as u32
}

/// Counts until the runtime stops it. The optimiser will not throw the loop
/// away: the result is observed through `black_box`.
#[unsafe(no_mangle)]
pub extern "C" fn molf_handle(_ptr: u32, _len: u32) -> u64 {
    let mut x: u64 = 0;
    loop {
        x = x.wrapping_add(1);
        core::hint::black_box(x);
    }
}
