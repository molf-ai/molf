//! What the command line and the window both say of a paired phone: its
//! short fingerprint and its dates, in one sentence each way (MB4).

use molf_proto::DeviceInfo;

use crate::t;

/// The first eight hex digits: what a person compares by eye.
pub fn short(fingerprint: &str) -> String {
    fingerprint.chars().take(8).collect()
}

/// When the phone was paired and last seen, as one whole sentence: the two
/// variants are two messages, not a fragment put into a slot.
pub fn dates(device: &DeviceInfo) -> String {
    let paired = civil(device.paired_at);
    match device.last_seen {
        Some(at) => t!("device-dates-seen", paired = paired, seen = civil(at)),
        None => t!("device-dates-never-seen", paired = paired),
    }
}

/// `YYYY-MM-DD HH:MM` in UTC from seconds since the epoch: what the device
/// list shows of a date, without a calendar crate for two lines of output.
fn civil(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rest / 3600, (rest % 3600) / 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn civil_dates_are_what_a_calendar_says() {
        assert_eq!(super::civil(0), "1970-01-01 00:00");
        assert_eq!(super::civil(1_790_380_800), "2026-09-26 00:00");
        assert_eq!(super::civil(951_782_400 + 3660), "2000-02-29 01:01");
    }
}
