//! The whole terminal as bytes and back: what a session's holder keeps for
//! the next daemon.
//!
//! The engine's format is "a work in progress without a binary-compatibility
//! guarantee" (`snapshot.h`), so every blob starts with the Ghostty commit that wrote it
//! and is read only by the same commit: a daemon built on another one starts
//! from a clean screen instead of trusting a decoder with bytes it was never
//! promised to understand.

use std::ffi::c_void;
use std::os::raw::c_int;

use crate::{Result_, SUCCESS, Term, Terminal, ghostty_free};

pub(crate) const OPT_CONTINUATION_MAX_BYTES: c_int = 32;
/// How much of an unfinished escape sequence a terminal keeps for a
/// snapshot. Without it a sequence cut by a checkpoint is lost, and what
/// follows it is read as text; 64 KiB covers every sequence but an image.
pub(crate) const CONTINUATION_LIMIT: usize = 64 * 1024;
const DECODER_OPT_MAX_CONTINUATION_BYTES: c_int = 1;
const DECODER_OPT_RETAIN_CONTINUATION: c_int = 2;
const DECODER_OPT_KITTY_IMAGE_STORAGE_LIMIT: c_int = 4;

/// The commit libghostty-vt was built from (`build.rs`, `vendor/ghostty.toml`).
const ENGINE: &str = env!("GHOSTTY_REV");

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

/// Why a snapshot was not made or not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotError {
    /// The engine refused, with its result code.
    Engine(i32),
    /// Written by another build of the engine, named here; the format
    /// promises nothing across commits.
    OtherEngine(String),
    /// Not a snapshot of ours at all.
    Malformed,
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Engine(code) => write!(f, "the engine refused the snapshot ({code})"),
            Self::OtherEngine(rev) => write!(f, "the snapshot was written by engine {rev}, this is {ENGINE}"),
            Self::Malformed => write!(f, "not a terminal snapshot"),
        }
    }
}

impl std::error::Error for SnapshotError {}

fn check(rc: Result_) -> Result<(), SnapshotError> {
    if rc == SUCCESS { Ok(()) } else { Err(SnapshotError::Engine(rc)) }
}

impl Term {
    /// Screens, history, pictures, modes, cursor and an unfinished escape
    /// sequence, as one blob headed by the engine's commit.
    pub fn snapshot(&self) -> Result<Vec<u8>, SnapshotError> {
        self.snapshot_after(Vec::new())
    }

    /// [`snapshot`](Self::snapshot), appended to `head`: whoever keeps
    /// something of its own in front of the engine's blob — a session its
    /// marks — copies the engine's bytes once, not twice.
    pub fn snapshot_after(&self, mut blob: Vec<u8>) -> Result<Vec<u8>, SnapshotError> {
        let (mut ptr, mut len) = (std::ptr::null_mut::<u8>(), 0usize);
        check(unsafe { ghostty_snapshot_encode_alloc(self.raw, std::ptr::null(), &mut ptr, &mut len) })?;
        blob.reserve_exact(1 + ENGINE.len() + len);
        blob.push(ENGINE.len() as u8);
        blob.extend_from_slice(ENGINE.as_bytes());
        blob.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
        unsafe { ghostty_free(std::ptr::null(), ptr, len) };
        Ok(blob)
    }

    /// The terminal a [`snapshot`](Self::snapshot) describes, with no hooks
    /// and the given limits of history and, in bytes a screen, of pictures:
    /// the blob does not carry them, and the oldest pictures past the limit
    /// stay behind. Anything else — another engine, a cut or corrupted blob
    /// — is an error, never a crash.
    pub fn restore(blob: &[u8], scrollback_lines: usize, image_storage: u64) -> Result<Self, SnapshotError> {
        let (&len, rest) = blob.split_first().ok_or(SnapshotError::Malformed)?;
        let (rev, bytes) = rest.split_at_checked(len as usize).ok_or(SnapshotError::Malformed)?;
        if rev != ENGINE.as_bytes() {
            return Err(SnapshotError::OtherEngine(String::from_utf8_lossy(rev).into_owned()));
        }
        let mut decoder: Decoder = std::ptr::null_mut();
        check(unsafe {
            ghostty_snapshot_decoder_new_buf(std::ptr::null(), &mut decoder, bytes.as_ptr(), bytes.len())
        })?;
        // The same continuation limit the terminal had: a restored terminal
        // is checkpointed again, and an escape cut then must survive too.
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
        .and_then(|()| {
            check(unsafe {
                ghostty_snapshot_decoder_set(
                    decoder,
                    DECODER_OPT_KITTY_IMAGE_STORAGE_LIMIT,
                    &image_storage as *const u64 as *const c_void,
                )
            })
        })
        .and_then(|()| check(unsafe { ghostty_snapshot_decoder_decode(decoder, &mut raw) }));
        unsafe { ghostty_snapshot_decoder_free(decoder) };
        decoded.map(|()| Term::from_raw(raw, scrollback_lines))
    }
}
