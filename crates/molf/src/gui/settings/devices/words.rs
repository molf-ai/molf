//! What the Devices page says of a paired phone: its short fingerprint and
//! its dates (MB4) — how long ago, with the exact dates on hover. The
//! command line's `molf --devices` is the daemon's binary's, with words of
//! its own (`molf-server`'s `cli.rs`): two binaries, two catalogues.

use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Local, TimeZone as _};
use molf_proto::DeviceInfo;

use crate::t;

/// The first eight hex digits: what a person compares by eye.
pub fn short(fingerprint: &str) -> String {
    fingerprint.chars().take(8).collect()
}

/// When the phone was paired and last seen, as one whole sentence: the two
/// variants are two messages, not a fragment put into a slot.
pub fn dates(device: &DeviceInfo) -> String {
    let paired = local(device.paired_at);
    match device.last_seen {
        Some(at) => t!("device-dates-seen", paired = paired, seen = local(at)),
        None => t!("device-dates-never-seen", paired = paired),
    }
}

/// "Paired 2 days ago".
pub fn paired_ago(device: &DeviceInfo) -> String {
    let (unit, count) = ago(now_secs(), device.paired_at);
    t!("device-paired-ago", unit = unit, count = count)
}

/// "Connected now", "Last seen 3 hours ago" or "Not seen since pairing".
pub fn seen_ago(device: &DeviceInfo) -> String {
    match device.last_seen {
        _ if device.connected => t!("device-connected"),
        Some(at) => {
            let (unit, count) = ago(now_secs(), at);
            t!("device-seen-ago", unit = unit, count = count)
        }
        None => t!("device-never-seen"),
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// How long ago, in the largest unit that fits: the catalogue picks the
/// whole sentence by the unit and the count, so no unit word is ever put
/// into a slot. A date in the future — a clock set back — is "now".
fn ago(now: u64, then: u64) -> (&'static str, u64) {
    let secs = now.saturating_sub(then);
    let (minute, hour, day) = (60, 3600, 86_400);
    match secs {
        s if s < minute => ("now", 0),
        s if s < hour => ("minute", s / minute),
        s if s < day => ("hour", s / hour),
        s if s < 30 * day => ("day", s / day),
        s if s < 365 * day => ("month", s / (30 * day)),
        s => ("year", s / (365 * day)),
    }
}

/// `YYYY-MM-DD HH:MM` in the computer's own time zone: a phone paired in
/// the evening must not read as paired the next morning.
fn local(secs: u64) -> String {
    match Local.timestamp_opt(secs as i64, 0).single() {
        Some(at) => at.format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::ago;

    #[test]
    fn ago_takes_the_largest_unit_that_fits() {
        let now = 1_790_380_800;
        assert_eq!(ago(now, now), ("now", 0));
        assert_eq!(ago(now, now + 30), ("now", 0));
        assert_eq!(ago(now, now - 59), ("now", 0));
        assert_eq!(ago(now, now - 60), ("minute", 1));
        assert_eq!(ago(now, now - 3 * 3600 - 59), ("hour", 3));
        assert_eq!(ago(now, now - 86_400), ("day", 1));
        assert_eq!(ago(now, now - 29 * 86_400), ("day", 29));
        assert_eq!(ago(now, now - 30 * 86_400), ("month", 1));
        assert_eq!(ago(now, now - 400 * 86_400), ("year", 1));
    }
}
