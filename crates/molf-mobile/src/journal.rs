use std::{
    collections::VecDeque,
    fmt::Write as _,
    sync::{LazyLock, Mutex},
};

use tracing::{
    Event, Level, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context};

const KEPT: usize = 4000;

pub(crate) struct Journal {
    lines: Mutex<(u64, VecDeque<String>)>,
}

pub(crate) static JOURNAL: LazyLock<Journal> = LazyLock::new(|| Journal { lines: Mutex::new((0, VecDeque::new())) });

impl Journal {
    pub(crate) fn push(&self, line: String) {
        let mut lines = self.lines.lock().unwrap();
        lines.0 += 1;
        lines.1.push_back(line);
        if lines.1.len() > KEPT {
            lines.1.pop_front();
        }
    }

    pub(crate) fn since(&self, seen: u64) -> (Vec<String>, u64) {
        let lines = self.lines.lock().unwrap();
        let (end, kept) = (&lines.0, &lines.1);
        let first = end - kept.len() as u64;
        let skip = seen.saturating_sub(first) as usize;
        (kept.iter().skip(skip).cloned().collect(), *end)
    }
}

pub(crate) struct JournalLayer;

impl<S: Subscriber> Layer<S> for JournalLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if *event.metadata().level() > Level::WARN && !event.metadata().target().starts_with("molf") {
            return;
        }
        let mut line = Line(String::new());
        event.record(&mut line);
        let stamp = stamp(std::time::SystemTime::now());
        JOURNAL.push(format!("{stamp} {} {}:{}", event.metadata().level(), event.metadata().target(), line.0));
    }
}

fn stamp(now: std::time::SystemTime) -> String {
    let millis = now.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
    let (days, of_day) = (millis.div_euclid(86_400_000), millis.rem_euclid(86_400_000));
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let (h, m, s, ms) = (of_day / 3_600_000, of_day / 60_000 % 60, of_day / 1000 % 60, of_day % 1000);
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}.{ms:03}Z")
}

struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.0, " {value:?}");
        } else {
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            let _ = write!(self.0, " {value}");
        } else {
            let _ = write!(self.0, " {}={value}", field.name());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_in_utc() {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_791_025_864_123);
        assert_eq!(stamp(at), "2026-10-03T11:11:04.123Z");
        assert_eq!(stamp(std::time::UNIX_EPOCH + std::time::Duration::from_secs(951_782_400)), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn hands_out_what_was_not_seen_and_forgets_the_oldest() {
        let journal = Journal { lines: Mutex::new((0, VecDeque::new())) };
        for n in 0..KEPT + 10 {
            journal.push(n.to_string());
        }
        let (all, end) = journal.since(0);
        assert_eq!((all.len(), all[0].as_str(), end), (KEPT, "10", (KEPT + 10) as u64));
        journal.push("new".into());
        assert_eq!(journal.since(end), (vec!["new".to_string()], end + 1));
    }
}
