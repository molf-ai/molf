use std::ffi::c_void;
use std::os::raw::c_int;

use crate::{Result_, SUCCESS, Term, Terminal, ghostty_free};

pub(crate) const OPT_CONTINUATION_MAX_BYTES: c_int = 31;
pub(crate) const CONTINUATION_LIMIT: usize = 64 * 1024;
const DECODER_OPT_MAX_CONTINUATION_BYTES: c_int = 0;
const DECODER_OPT_RETAIN_CONTINUATION: c_int = 1;

type Decoder = *mut c_void;

unsafe extern "C" {
    fn ghostty_snapshot_encode_alloc(
        terminal: Terminal,
        allocator: *const c_void,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> Result_;
    fn ghostty_snapshot_decoder_new_buf(
        allocator: *const c_void,
        decoder: *mut Decoder,
        ptr: *const u8,
        len: usize,
    ) -> Result_;
    fn ghostty_snapshot_decoder_set(decoder: Decoder, option: c_int, value: *const c_void) -> Result_;
    fn ghostty_snapshot_decoder_decode(decoder: Decoder, terminal: *mut Terminal) -> Result_;
    fn ghostty_snapshot_decoder_free(decoder: Decoder);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotError(pub i32);

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "terminal snapshot failed ({})", self.0)
    }
}

impl std::error::Error for SnapshotError {}

fn check(rc: Result_) -> Result<(), SnapshotError> {
    if rc == SUCCESS { Ok(()) } else { Err(SnapshotError(rc)) }
}

impl Term {
    pub fn snapshot(&self) -> Result<Vec<u8>, SnapshotError> {
        let (mut ptr, mut len) = (std::ptr::null_mut::<u8>(), 0usize);
        check(unsafe { ghostty_snapshot_encode_alloc(self.raw, std::ptr::null(), &mut ptr, &mut len) })?;
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
        unsafe { ghostty_free(std::ptr::null(), ptr, len) };
        Ok(bytes)
    }

    pub fn restore(bytes: &[u8], scrollback_lines: usize) -> Result<Self, SnapshotError> {
        let mut decoder: Decoder = std::ptr::null_mut();
        check(unsafe {
            ghostty_snapshot_decoder_new_buf(std::ptr::null(), &mut decoder, bytes.as_ptr(), bytes.len())
        })?;
        let (limit, retain) = (CONTINUATION_LIMIT, true);
        let mut raw: Terminal = std::ptr::null_mut();
        let decoded = check(unsafe {
            ghostty_snapshot_decoder_set(
                decoder,
                DECODER_OPT_MAX_CONTINUATION_BYTES,
                &limit as *const usize as *const c_void,
            )
        })
        .and_then(|()| {
            check(unsafe {
                ghostty_snapshot_decoder_set(
                    decoder,
                    DECODER_OPT_RETAIN_CONTINUATION,
                    &retain as *const bool as *const c_void,
                )
            })
        })
        .and_then(|()| check(unsafe { ghostty_snapshot_decoder_decode(decoder, &mut raw) }));
        unsafe { ghostty_snapshot_decoder_free(decoder) };
        decoded.map(|()| Term::from_raw(raw, scrollback_lines))
    }
}
