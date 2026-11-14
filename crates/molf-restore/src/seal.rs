//! A session's output as it lies on disk: gzip, then sealed (D329, D335,
//! D348).
//!
//! The output is what the person saw in their terminal — commands, paths,
//! now and then a token — so it is never on disk in the clear, for a search
//! to find. ChaCha20-Poly1305 from `ring`: a 256-bit key from
//! `sessions/key` ([`Key`]), a random
//! nonce for every write, and the session's id and the format in the
//! associated data, so a file moved into another session's folder, or read
//! as another version, fails like a corrupted one. ChaCha20 rather than
//! AES-GCM: the same speed with AES instructions and no table lookups
//! without them; either is ~0.1 ms for a 500 KiB tail (write-cost.md).
//!
//! The file: `MOLF`, the format byte, the nonce, the sealed gzip stream.
//! Inside, before gzip: the marks, the history, the frame, each with its
//! length — no serde, three fields do not need it.

use std::io::{Read, Write};

use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};

use crate::keys::Key;

const MAGIC: &[u8; 4] = b"MOLF";

/// The format of `output.bin`; part of the associated data, so a file of
/// another version does not open even if its header were rewritten.
pub const FORMAT: u8 = 1;

/// The most a sealed file may inflate to. The data is our own and
/// authenticated, so this guards only against a bug of ours: 2 000 lines
/// are well under a megabyte, a frame tens of kilobytes.
const MAX_PLAIN: u64 = 256 << 20;

/// What is kept of a session's output.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    /// The last lines of the primary screen as VT.
    pub history: Vec<u8>,
    /// A full-screen program's last frame as VT, if one was on.
    pub frame: Option<Vec<u8>>,
    /// Where earlier restores left their caption. Kept with the history
    /// they point into, so the two can never be out of step: two files
    /// cannot be renamed into place at once.
    pub marks: Vec<Mark>,
}

/// A `Restored` caption: the line of the history it sits on and when the
/// output it closes was written. No words — the caption is worded in the
/// viewer's language when it is shown (D330).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub line: u32,
    pub time: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealError {
    /// The system's random source failed; nothing is written rather than
    /// written with a nonce that might repeat.
    Random,
    /// The key was refused by the cipher, or the sealing failed.
    Cipher,
    Compress,
}

impl std::fmt::Display for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SealError::Random => "the system's random source failed",
            SealError::Cipher => "the output could not be sealed",
            SealError::Compress => "the output could not be compressed",
        })
    }
}

impl std::error::Error for SealError {}

/// Why a file did not open. All of them mean the same to the caller — the
/// file is dropped, alone — and differ only in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// Not our header, or another format.
    Format,
    /// Another key, another session's file, or a byte changed.
    Authentication,
    /// Authentic, but not what this format holds: a bug, not an attack.
    Malformed,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            OpenError::Format => "not a session output file of this format",
            OpenError::Authentication => "does not open with this key for this session",
            OpenError::Malformed => "opened, but its content is malformed",
        })
    }
}

impl std::error::Error for OpenError {}

fn aad(session: u64) -> [u8; 21] {
    let mut aad = [0u8; 21];
    aad[..12].copy_from_slice(b"molf-restore");
    aad[12] = FORMAT;
    aad[13..].copy_from_slice(&session.to_le_bytes());
    aad
}

fn cipher(key: &Key) -> Result<LessSafeKey, SealError> {
    UnboundKey::new(&CHACHA20_POLY1305, key.as_bytes()).map(LessSafeKey::new).map_err(|_| SealError::Cipher)
}

/// The bytes of `output.bin` for `session`.
pub fn seal(key: &Key, session: u64, output: &Output) -> Result<Vec<u8>, SealError> {
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).map_err(|_| SealError::Random)?;

    let mut gzip = GzEncoder::new(Vec::with_capacity(output.history.len() / 6), Compression::default());
    gzip.write_all(&encode(output)).map_err(|_| SealError::Compress)?;
    let mut sealed = gzip.finish().map_err(|_| SealError::Compress)?;
    cipher(key)?
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad(session)), &mut sealed)
        .map_err(|_| SealError::Cipher)?;

    let mut file = Vec::with_capacity(MAGIC.len() + 1 + NONCE_LEN + sealed.len());
    file.extend_from_slice(MAGIC);
    file.push(FORMAT);
    file.extend_from_slice(&nonce);
    file.extend_from_slice(&sealed);
    Ok(file)
}

/// The output in `file`, if it is this session's and sealed with `key`.
/// Never panics on what it reads.
pub fn open(key: &Key, session: u64, file: &[u8]) -> Result<Output, OpenError> {
    let rest = file.strip_prefix(MAGIC.as_slice()).ok_or(OpenError::Format)?;
    let (&format, rest) = rest.split_first().ok_or(OpenError::Format)?;
    if format != FORMAT {
        return Err(OpenError::Format);
    }
    let (nonce, sealed) = rest.split_at_checked(NONCE_LEN).ok_or(OpenError::Format)?;
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| OpenError::Format)?;
    let mut sealed = sealed.to_vec();
    let cipher = cipher(key).map_err(|_| OpenError::Authentication)?;
    let gzip =
        cipher.open_in_place(nonce, Aad::from(aad(session)), &mut sealed).map_err(|_| OpenError::Authentication)?;

    let mut plain = Vec::new();
    GzDecoder::new(&gzip[..]).take(MAX_PLAIN).read_to_end(&mut plain).map_err(|_| OpenError::Malformed)?;
    decode(&plain).ok_or(OpenError::Malformed)
}

fn encode(output: &Output) -> Vec<u8> {
    let frame = output.frame.as_deref();
    let mut out =
        Vec::with_capacity(16 + output.marks.len() * 12 + output.history.len() + frame.map_or(0, <[u8]>::len));
    out.extend_from_slice(&(output.marks.len() as u32).to_le_bytes());
    for mark in &output.marks {
        out.extend_from_slice(&mark.line.to_le_bytes());
        out.extend_from_slice(&mark.time.to_le_bytes());
    }
    out.extend_from_slice(&(output.history.len() as u64).to_le_bytes());
    out.extend_from_slice(&output.history);
    match frame {
        Some(frame) => {
            out.push(1);
            out.extend_from_slice(&(frame.len() as u64).to_le_bytes());
            out.extend_from_slice(frame);
        }
        None => out.push(0),
    }
    out
}

fn decode(mut bytes: &[u8]) -> Option<Output> {
    fn take<'a>(bytes: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
        let (head, rest) = bytes.split_at_checked(len)?;
        *bytes = rest;
        Some(head)
    }
    fn u32_of(bytes: &mut &[u8]) -> Option<u32> {
        Some(u32::from_le_bytes(take(bytes, 4)?.try_into().ok()?))
    }
    fn u64_of(bytes: &mut &[u8]) -> Option<u64> {
        Some(u64::from_le_bytes(take(bytes, 8)?.try_into().ok()?))
    }

    let count = u32_of(&mut bytes)?;
    // Checked against what is left before anything is allocated for it.
    if (count as usize).checked_mul(12)? > bytes.len() {
        return None;
    }
    let mut marks = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let line = u32_of(&mut bytes)?;
        let time = u64_of(&mut bytes)? as i64;
        marks.push(Mark { line, time });
    }
    let len = usize::try_from(u64_of(&mut bytes)?).ok()?;
    let history = take(&mut bytes, len)?.to_vec();
    let frame = match take(&mut bytes, 1)? {
        [0] => None,
        [1] => {
            let len = usize::try_from(u64_of(&mut bytes)?).ok()?;
            Some(take(&mut bytes, len)?.to_vec())
        }
        _ => return None,
    };
    bytes.is_empty().then_some(Output { history, frame, marks })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Output {
        Output {
            history: b"\x1b[1mls\x1b[0m\r\nproject  \x1b[34msrc\x1b[0m\r\n".repeat(200),
            frame: Some(b"\x1b[48;5;236m~ vim ~\x1b[0m".to_vec()),
            marks: vec![Mark { line: 3, time: 1_793_000_000 }, Mark { line: 90, time: 1_793_100_000 }],
        }
    }

    fn key(byte: u8) -> Key {
        Key::from_bytes(&[byte; 32]).unwrap()
    }

    #[test]
    fn what_is_sealed_opens_as_it_was() {
        let output = sample();
        let file = seal(&key(1), 42, &output).unwrap();
        assert_eq!(open(&key(1), 42, &file).unwrap(), output);
        let none = Output { frame: None, marks: vec![], ..sample() };
        assert_eq!(open(&key(1), 42, &seal(&key(1), 42, &none).unwrap()).unwrap(), none);
    }

    #[test]
    fn the_output_is_not_on_disk_in_the_clear() {
        let file = seal(&key(1), 42, &sample()).unwrap();
        assert!(!file.windows(7).any(|w| w == b"project"));
        assert!(file.len() < sample().history.len() / 4, "compressed: {} bytes", file.len());
    }

    #[test]
    fn every_write_has_its_own_nonce() {
        assert_ne!(seal(&key(1), 42, &sample()).unwrap(), seal(&key(1), 42, &sample()).unwrap());
    }

    #[test]
    fn another_session_another_key_or_a_changed_byte_does_not_open() {
        let file = seal(&key(1), 42, &sample()).unwrap();
        assert_eq!(open(&key(1), 43, &file), Err(OpenError::Authentication), "another session's id");
        assert_eq!(open(&key(2), 42, &file), Err(OpenError::Authentication), "another key");
        for at in [MAGIC.len() + 1, MAGIC.len() + 1 + NONCE_LEN + 5, file.len() - 1] {
            let mut bad = file.clone();
            bad[at] ^= 0x01;
            assert_eq!(open(&key(1), 42, &bad), Err(OpenError::Authentication), "byte {at} changed");
        }
        let mut other_format = file.clone();
        other_format[MAGIC.len()] = FORMAT + 1;
        assert_eq!(open(&key(1), 42, &other_format), Err(OpenError::Format));
    }

    #[test]
    fn a_cut_or_foreign_file_is_an_error_not_a_panic() {
        let file = seal(&key(1), 42, &sample()).unwrap();
        for len in 0..40.min(file.len()) {
            assert!(open(&key(1), 42, &file[..len]).is_err());
        }
        assert!(open(&key(1), 42, &file[..file.len() - 1]).is_err());
        assert!(open(&key(1), 42, b"{\"version\":1}").is_err());
        assert!(decode(&[0xff, 0xff, 0xff, 0xff]).is_none(), "a count larger than the data");
    }
}
