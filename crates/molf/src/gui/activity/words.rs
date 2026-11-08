//! An entry in the window's words — once, for every place that draws it.
//! A host's standing comes worded from `host::status`, a condition from
//! `problems`, the rest from here; every sentence is a whole message of
//! the catalogue with its facts in slots.

use molf_core::activity::{Act, NotSent, Progress, Refused, Unit, Voice, What};
use molf_proto::{Remedy, SetLabel};

use super::Entry;
use crate::{
    gui::{shell::Shell, table::LOCAL},
    t,
};

/// What a row says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Words {
    /// What it is, as a sentence.
    pub title: String,
    /// Where: `settings.json:3:5`, `rednite: daemon.json`.
    pub place: Option<String>,
    /// One sentence of molf's own more.
    pub detail: Option<String>,
    /// What the other side said, shown as it came — `ssh`'s words, a
    /// parser's, the system's: data, under "Details" or in a mono block.
    pub said: Option<String>,
    /// The few words the button says for it when it is alone there.
    pub short: String,
    /// How far, in words: "1.2 of 3.4 MB".
    pub progress: Option<String>,
}

impl Words {
    /// The whole of it as one line, for whoever reads the window from
    /// outside and for the tests.
    pub fn spoken(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{} / {detail}", self.title),
            None => self.title.clone(),
        }
    }
}

pub fn of(shell: &Shell, entry: &Entry) -> Words {
    let host = entry.scope.host().unwrap_or(LOCAL);
    let far = shell.far_name(host);
    let progress = entry.progress.as_ref().and_then(amount);
    let plain = |title: String| Words { short: title.clone(), title, progress: progress.clone(), ..Words::default() };
    match &entry.what {
        What::Host(_) => {
            if !shell.links.contains_key(&host) {
                return Words::default();
            }
            let status = shell.status(host);
            Words {
                title: status.title,
                place: None,
                detail: status.detail,
                said: status.said,
                short: match &progress {
                    Some(_) => match entry.progress.and_then(|p| p.fraction()) {
                        Some(share) => t!("activity-percent", what = status.short, percent = percent(share)),
                        None => status.short,
                    },
                    None => status.short,
                },
                progress,
            }
        }
        What::Condition(kind) => {
            let (place, message, detail) = crate::gui::problems::condition_words(kind, entry.about.as_ref());
            let place = match shell.daemon_named(host) {
                Some(name) => t!("problem-place-on", host = name.as_str(), place = place),
                None => place,
            };
            Words { short: message.clone(), title: message, place: Some(place), said: detail, ..Words::default() }
        }
        What::Sending { name, .. } => {
            let title = match &far {
                Some(far) => t!("file-sending-to", name = name.as_str(), host = far.as_str()),
                None => t!("file-saving-here", name = name.as_str()),
            };
            let session = match &entry.scope {
                molf_core::activity::Scope::Session(key) => shell.session(*key).map(|s| s.name.clone()),
                _ => None,
            };
            let short = match entry.progress.and_then(|p| p.fraction()) {
                Some(share) => {
                    t!("activity-percent", what = t!("file-sending", name = name.as_str()), percent = percent(share))
                }
                None => t!("file-sending", name = name.as_str()),
            };
            Words { title, place: session, short, progress, ..Words::default() }
        }
        What::NotSent { name, why } => {
            let title = match &far {
                Some(far) => t!("file-not-sent", name = name.as_str(), host = far.as_str()),
                None => t!("file-not-saved", name = name.as_str()),
            };
            let detail = match why {
                NotSent::Refused => Some(t!("file-not-sent-lost")),
                NotSent::Unreadable => Some(t!("file-not-sent-unreadable")),
            };
            Words { short: title.clone(), title, detail, ..Words::default() }
        }
        What::FoldersNotSent => plain(t!("file-folders-not-sent", host = far.unwrap_or_default())),
        What::Recording => {
            let elapsed = shell.dictation().map(crate::gui::voice::elapsed_words).unwrap_or_default();
            Words {
                title: t!("voice-recording"),
                short: t!("activity-recording", elapsed = elapsed),
                ..plain(String::new())
            }
        }
        What::Transcribing => plain(t!("voice-transcribing")),
        What::Voice(voice) => plain(match voice {
            Voice::NothingHeard => t!("voice-nothing-heard"),
            Voice::TerminalGone => t!("voice-terminal-gone"),
            Voice::NoMicrophone => t!("voice-no-microphone"),
            Voice::NoApiKey => t!("voice-no-api-key"),
            Voice::Disabled => t!("voice-disabled"),
            Voice::TooLong => t!("voice-too-long"),
            Voice::Refused | Voice::Failed => t!("error-failed"),
        }),
        What::Refused(refused) => plain(match refused {
            Refused::SelectionMoved => t!("error-stale"),
            _ => t!("error-failed"),
        }),
        What::Words { title, text, detail } => match title {
            Some(title) => {
                Words { title: title.clone(), short: title.clone(), detail: Some(text.clone()), ..plain(String::new()) }
            }
            None => Words { said: detail.clone(), ..plain(text.clone()) },
        },
    }
}

/// "1.2 of 3.4 MB", "0:07".
fn amount(progress: &Progress) -> Option<String> {
    match progress.unit {
        Unit::Bytes => {
            let done = megabytes(progress.done);
            Some(match progress.total {
                Some(total) => t!("activity-megabytes-of", done = done, total = megabytes(total)),
                None => t!("activity-megabytes", done = done),
            })
        }
        Unit::Seconds => None,
    }
}

/// Bytes as megabytes with one decimal.
pub fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_000_000.0)
}

fn percent(share: f32) -> u32 {
    (share * 100.0).round() as u32
}

/// What a button says: by what it does, the same wherever it is offered.
pub fn label(act: &Act) -> String {
    match act {
        Act::Retry => t!("host-retry"),
        Act::Cancel => t!("activity-stop"),
        Act::Dismiss => t!("remedy-dismiss"),
        Act::Link(action) => crate::gui::host::status::label(*action),
        Act::OpenFile(_) | Act::Remedy(Remedy::OpenFile) => t!("remedy-open-file"),
        Act::OpenSettings => t!("activity-open-settings"),
        Act::OpenLog => t!("activity-open-log"),
        Act::ContinueWithoutHistory => t!("daemon-keyring-wait-skip"),
        Act::Remedy(Remedy::ShowSetting) => t!("remedy-show-setting"),
        Act::Remedy(Remedy::Set { label: SetLabel::TurnOff, .. }) => t!("remedy-turn-off"),
        Act::Remedy(Remedy::UnlockKeyring) => crate::gui::problems::unlock_label(),
        Act::Remedy(Remedy::CreateKeyring) => t!("remedy-create-keyring"),
        Act::Remedy(Remedy::Dismiss) => t!("remedy-dismiss"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_megabytes_with_one_decimal() {
        assert_eq!(megabytes(1_234_567), "1.2");
        assert_eq!(megabytes(3_400_000), "3.4");
        assert_eq!(megabytes(0), "0.0");
    }
}
