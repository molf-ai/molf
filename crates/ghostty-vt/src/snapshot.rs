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
        Self::decode(bytes, scrollback_lines)
            .or_else(|error| recounted(bytes).ok_or(error).and_then(|bytes| Self::decode(&bytes, scrollback_lines)))
    }

    fn decode(bytes: &[u8], scrollback_lines: usize) -> Result<Self, SnapshotError> {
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

const ENVELOPE_LEN: usize = 10;
const RECORD_HEADER_LEN: usize = 10;
const PAGE_HEADER_LEN: usize = 20;
const STYLE_ENTRY_LEN: usize = 18;
const PAGE_TAG: u16 = 3;
const FINISH_TAG: u16 = 6;

pub(crate) fn recounted(snapshot: &[u8]) -> Option<Vec<u8>> {
    let mut fixed = snapshot.to_vec();
    let mut at = ENVELOPE_LEN;
    loop {
        let tag = le16(snapshot, at)?;
        let payload_at = at + RECORD_HEADER_LEN;
        let end = payload_at + le32(snapshot, at + 2)? as usize;
        let payload = snapshot.get(payload_at..end)?;
        if tag == PAGE_TAG {
            let (styles, links) = framed_counts(payload)?;
            fixed[payload_at + 4..payload_at + 6].copy_from_slice(&styles.to_le_bytes());
            fixed[payload_at + 6..payload_at + 8].copy_from_slice(&links.to_le_bytes());
            let crc = crc32c(fixed[at..at + 6].iter().chain(&fixed[payload_at..end]));
            fixed[at + 6..payload_at].copy_from_slice(&crc.to_le_bytes());
        }
        if tag == FINISH_TAG {
            return Some(fixed);
        }
        at = end;
    }
}

fn framed_counts(page: &[u8]) -> Option<(u16, u16)> {
    let [cols, rows, styles, links, style_capacity] = [0, 2, 4, 6, 8].map(|at| le16(page, at));
    let (cols, rows, links) = (cols?, rows?, links?);
    let ascending_styles = (0..styles?.min(style_capacity?))
        .map(|entry| le16(page, PAGE_HEADER_LEN + STYLE_ENTRY_LEN * entry as usize))
        .scan(0, |last, id| id.filter(|&id| id > *last).inspect(|&id| *last = id))
        .count() as u16;
    (0..=ascending_styles).rev().find_map(|styles| {
        let (mut at, mut last) = (PAGE_HEADER_LEN + STYLE_ENTRY_LEN * styles as usize, 0);
        for kept in 0..=links {
            if grid_end(page, at, cols, rows) == Some(page.len()) {
                return Some((styles, kept));
            }
            last = le16(page, at).filter(|&id| id > last)?;
            at = hyperlink_end(page, at)?;
        }
        None
    })
}

fn hyperlink_end(page: &[u8], at: usize) -> Option<usize> {
    let id_end = match *page.get(at + 2)? {
        1 => at + 7,
        2 => at + 7 + le32(page, at + 3)? as usize,
        _ => return None,
    };
    Some(id_end + 4 + le32(page, id_end)? as usize)
}

fn grid_end(page: &[u8], mut at: usize, cols: u16, rows: u16) -> Option<usize> {
    for _ in 0..rows {
        let (flags, cells) = (*page.get(at)?, le16(page, at + 1)?);
        if cells > cols {
            return None;
        }
        at += 3 + (1 << ((flags >> 4) & 3)) * cells as usize;
    }
    let graphemes = le32(page, at)?;
    at += 4;
    for _ in 0..graphemes {
        at += 6 + 4 * le16(page, at + 4)? as usize;
    }
    Some(at)
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

pub(crate) fn crc32c<'a>(bytes: impl IntoIterator<Item = &'a u8>) -> u32 {
    !bytes.into_iter().fold(!0u32, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| (crc >> 1) ^ (0x82f6_3b78 & (crc & 1).wrapping_neg()))
    })
}
