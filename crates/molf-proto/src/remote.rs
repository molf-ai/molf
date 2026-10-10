//! What the phone and the pairing dialog exchange with the daemon beyond
//! sessions (spec/mobile.md, MB4–MB6).

use serde::{Deserialize, Serialize};

/// A paired phone, as the list of devices shows it. Its identity is the
/// fingerprint — SHA-256 of its certificate's DER, 64 hex digits — and the
/// name is only a caption (D126).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub fingerprint: String,
    pub name: String,
    /// Seconds since the Unix epoch.
    pub paired_at: u64,
    /// When it last connected, seconds since the epoch; `None` before it
    /// ever came back after pairing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<u64>,
    /// Connected to the daemon at the moment it answered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub connected: bool,
}

/// One key of the phone's extra rows (MB6): a name, and what a swipe up
/// on it types instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtraKey {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub popup: Option<String>,
}

/// Why the pairing window is no longer open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingClosedReason {
    Paired,
    /// A guest sent the wrong secret. One attempt is all a guest gets, and
    /// the person sees that somebody knocked (MB4).
    Failed,
    /// Five minutes passed, or a newer `OpenPairing` replaced this one.
    Expired,
}
