//! What a mark on a row of history says (D330), in the viewer's words: the
//! daemon sends the row and the kind, the caption is put together here, in
//! this window's language and time zone — which is why it is not text in
//! the output, where a search would find it and a program could fake it.

use chrono::{Datelike as _, Local, TimeZone as _, Timelike as _};
use molf_proto::MarkKind;

use crate::t;

/// The grey caption on a marked row.
pub fn caption(kind: &MarkKind) -> String {
    match kind {
        MarkKind::Restored { written: Some(secs) } => match Local.timestamp_opt(*secs, 0).single() {
            // Every part a slot of its own, the month picked by the
            // catalogue: a date is words too.
            Some(at) => t!(
                "terminal-mark-restored",
                day = at.day(),
                month = at.month(),
                year = at.year(),
                time = format!("{:02}:{:02}", at.hour(), at.minute())
            ),
            None => t!("terminal-mark-restored-unread"),
        },
        MarkKind::Restored { written: None } => t!("terminal-mark-restored-unread"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restored_caption_says_when_and_one_without_a_time_says_so() {
        let at = Local.with_ymd_and_hms(2026, 10, 30, 18, 42, 0).single().unwrap();
        assert_eq!(
            caption(&MarkKind::Restored { written: Some(at.timestamp()) }),
            "Restored session: 30 Oct 2026, 18:42"
        );
        assert_eq!(caption(&MarkKind::Restored { written: None }), "Earlier output could not be restored.");
    }
}
