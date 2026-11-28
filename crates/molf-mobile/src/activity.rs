//! What the phone tells a person beside a terminal (D342): the core's one
//! list of entries (`molf_core::activity`), fed here from each host's link,
//! the files the phone sends, the calls a daemon refused and the end of a
//! dictation — and handed to Kotlin as records it words from its own
//! resources. Kotlin draws the list (the icon in the bar and its sheet) and
//! the toasts (Snackbars); what a button does comes back as `Core::act`, and
//! is carried out here. A batch of files and its Retry live here, not in
//! Kotlin: the entry and the batch it would send again are one thing.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use molf_core::{
    activity::{self, Act, Activity, Kind, NotSent, Progress, Refused, Scope, Source, Voice, What},
    status::{Action, Reason},
};

use crate::{
    api::Key,
    files::OutgoingFile,
    types::{HostReason, host_reason, quick},
};

pub(crate) type Entry = activity::Entry<Key>;

/// How long a batch goes before it is an entry: a screenshot over a good
/// link is there sooner, and an icon that flashes by is only noise
/// (files-look.md, scene 3).
pub(crate) const SHOWN_AFTER: Duration = Duration::from_millis(500);

/// What the person has to do about an entry: the colour and the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ActivityKind {
    Note,
    Progress,
    Action,
    Failure,
}

/// What an entry says. Every message is a whole variant whose facts are
/// its fields; Kotlin finds the words.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ActivityWhat {
    /// How a host stands while it does not serve.
    Host { reason: HostReason },
    /// Files on their way to a session: the one going now, and how many
    /// the batch has.
    Sending { name: String, files: u32 },
    /// A file of a batch did not arrive, and nothing of the batch was
    /// pasted. `unreadable`: the phone could not read it; otherwise the
    /// daemon refused it or the connection ended under it.
    NotSent { name: String, unreadable: bool },
    /// How a dictation ended, when there is something to say.
    Voice { trouble: VoiceTrouble },
    /// A call the daemon refused, by what was asked (D91).
    Refused { call: RefusedCall },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VoiceTrouble {
    NothingHeard,
    /// The terminal it was for is gone: the text is in the clipboard.
    TerminalGone,
    /// The hearer's daemon has no key for the speech service.
    NoApiKey,
    /// Voice input is off on the hearer.
    Disabled,
    /// Longer than one request carries.
    TooLong,
    /// The speech service refused it.
    Refused,
    /// It could not be sent, or no answer came.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RefusedCall {
    /// The terminal did not take what was typed or pasted.
    Input,
    /// The session is gone: whatever was asked of it.
    NoSuchSession,
    /// The rows moved before the selection was read: nothing was copied
    /// rather than other text (T5).
    SelectionMoved,
    Copy,
    Rename,
    Stop,
    Spawn,
    /// The session could not be shown.
    Show,
}

/// A button of an entry; the first of an entry's is its main one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ActivityAct {
    /// A host out of reach: a try now.
    TryAgain,
    /// A host that no longer lets the phone in: the pairing screen, which
    /// is Kotlin's to open.
    PairAgain,
    /// A batch that did not arrive, sent whole again.
    Retry,
    /// A batch under way, stopped: what arrived is deleted there.
    Stop,
    /// A failure closed.
    Dismiss,
}

/// One entry as Kotlin draws it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ActivityEntry {
    /// Its number, by which a button names it to `Core::act`; a newer
    /// entry has a higher one.
    pub seq: u64,
    pub kind: ActivityKind,
    pub what: ActivityWhat,
    /// The host it is about, by fingerprint, and that host's name.
    pub host: Option<String>,
    pub host_name: Option<String>,
    /// The session it is about, and its name.
    pub session: Option<u64>,
    pub session_name: Option<String>,
    /// How far a task has come, in bytes; `total` is `None` while unknown.
    pub done: u64,
    pub total: Option<u64>,
    pub acts: Vec<ActivityAct>,
}

/// A batch of files on its way to a session, kept until it arrives, is
/// stopped or its failure closed: Retry sends it whole again.
pub(crate) struct Batch {
    pub(crate) host: String,
    pub(crate) session: u64,
    pub(crate) files: Vec<Arc<dyn OutgoingFile>>,
    /// The person stopped it; asked before every piece.
    pub(crate) stop: Arc<AtomicBool>,
    /// When the current run began: the entry waits `SHOWN_AFTER`.
    started: Option<Instant>,
}

/// A batch as a run sends it.
pub(crate) struct Run {
    pub(crate) host: String,
    pub(crate) session: u64,
    pub(crate) files: Vec<Arc<dyn OutgoingFile>>,
    pub(crate) stop: Arc<AtomicBool>,
}

/// What a button asks the rest of the core to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Then {
    /// Run batch `.0` again.
    Send(u64),
    /// Try the host now.
    TryHost(String),
}

/// What changed in one step, to be told once the feed is let go: the list
/// when it moved, under a number that only grows, and the toasts to pop up.
#[derive(Default)]
pub(crate) struct Told {
    pub(crate) list: Option<(u64, Vec<Entry>)>,
    pub(crate) toasts: Vec<Entry>,
}

/// The phone's entries and the batches behind them.
#[derive(Default)]
pub(crate) struct Feed {
    activity: Activity<Key>,
    batches: HashMap<u64, Batch>,
    next_batch: u64,
    /// The number of the list last told: Kotlin is told from several
    /// threads, and keeps only a list newer than the one it has.
    revision: u64,
}

impl Feed {
    /// `f` on the feed, and what of it is to be told.
    pub(crate) fn change<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> (T, Told) {
        let before: Vec<Entry> = self.activity.list().into_iter().cloned().collect();
        let out = f(self);
        let after: Vec<Entry> = self.activity.list().into_iter().cloned().collect();
        let list = (before != after).then(|| {
            self.revision += 1;
            (self.revision, after)
        });
        (out, Told { list, toasts: self.activity.toasts() })
    }

    pub(crate) fn list(&self) -> Vec<Entry> {
        self.activity.list().into_iter().cloned().collect()
    }

    /// How a host stands, in place of what it stood as.
    pub(crate) fn link(&mut self, host: &str, entry: Option<Entry>) {
        self.activity.set(&Source::Link(host.to_string()), entry.into_iter().collect());
    }

    /// Something said once: a toast.
    pub(crate) fn say(&mut self, entry: Entry) {
        self.activity.say(entry);
    }

    /// The host left the phone: its entries go, and its batches stop.
    pub(crate) fn forget_host(&mut self, host: &str) {
        self.activity.forget_host(&host.to_string());
        self.activity.clear(&Source::Link(host.to_string()));
        for batch in self.batches.values().filter(|b| b.host == host) {
            batch.stop.store(true, Ordering::Release);
        }
    }

    /// A new batch, not yet running; its number.
    pub(crate) fn batch(&mut self, host: String, session: u64, files: Vec<Arc<dyn OutgoingFile>>) -> u64 {
        self.next_batch += 1;
        let stop = Arc::new(AtomicBool::new(false));
        self.batches.insert(self.next_batch, Batch { host, session, files, stop, started: None });
        self.next_batch
    }

    /// Batch `id` begins a run now; `None` when it is gone meanwhile —
    /// its failure closed, its host forgotten.
    pub(crate) fn start(&mut self, id: u64, now: Instant) -> Option<Run> {
        let batch = self.batches.get_mut(&id)?;
        batch.started = Some(now);
        Some(Run {
            host: batch.host.clone(),
            session: batch.session,
            files: batch.files.clone(),
            stop: batch.stop.clone(),
        })
    }

    /// How far batch `id` has come with `name`. Not an entry for its
    /// first `SHOWN_AFTER`; after, one that moves in place.
    pub(crate) fn sending(&mut self, id: u64, name: &str, done: u64, total: u64, now: Instant) {
        let Some(batch) = self.batches.get(&id) else { return };
        if batch.stop.load(Ordering::Acquire) {
            return;
        }
        let source = Source::Upload(id);
        let early = batch.started.is_none_or(|started| now.duration_since(started) < SHOWN_AFTER);
        if early && self.activity.get(&source).is_none() {
            return;
        }
        let files = batch.files.len() as u32;
        let key = Key::new(batch.host.clone(), batch.session);
        let entry =
            Entry::new(source, Scope::Session(key), Kind::Progress, What::Sending { name: name.to_string(), files })
                .with_progress(Progress { done, total: Some(total) })
                .with_acts(vec![Act::Cancel])
                .by_person();
        self.activity.put(entry);
    }

    /// `name` of batch `id` did not arrive: a failure the person caused,
    /// with Retry, until Retry or a cross.
    pub(crate) fn not_sent(&mut self, id: u64, name: &str, why: NotSent) {
        let Some(batch) = self.batches.get(&id) else { return };
        let key = Key::new(batch.host.clone(), batch.session);
        let entry = Entry::new(
            Source::Upload(id),
            Scope::Session(key),
            Kind::Failure,
            What::NotSent { name: name.to_string(), why },
        )
        .with_acts(vec![Act::Retry, Act::Dismiss])
        .by_person();
        self.activity.put(entry);
    }

    /// Batch `id` arrived, or was stopped: it and its entry go.
    pub(crate) fn over(&mut self, id: u64) {
        self.activity.clear(&Source::Upload(id));
        self.batches.remove(&id);
    }

    /// A button of entry `seq`: what is done here is done; what needs the
    /// rest of the core is answered.
    pub(crate) fn act(&mut self, seq: u64, act: ActivityAct) -> Option<Then> {
        let source = self.activity.list().into_iter().find(|e| e.seq == seq)?.source.clone();
        match (source, act) {
            (Source::Upload(id), ActivityAct::Retry) => {
                let batch = self.batches.get(&id)?;
                batch.stop.store(false, Ordering::Release);
                self.activity.clear(&Source::Upload(id));
                Some(Then::Send(id))
            }
            (Source::Upload(id), ActivityAct::Stop) => {
                // The run sees it before its next piece, and ends the
                // batch; the entry goes now, not a piece later.
                if let Some(batch) = self.batches.get(&id) {
                    batch.stop.store(true, Ordering::Release);
                }
                self.activity.clear(&Source::Upload(id));
                None
            }
            (Source::Upload(id), ActivityAct::Dismiss) => {
                self.over(id);
                None
            }
            (Source::Link(host), ActivityAct::TryAgain) => Some(Then::TryHost(host)),
            _ => None,
        }
    }
}

/// How the host of `link` stands, as an entry; none while it serves. The
/// reason is the phone's (`host_reason`): through the quick tries a lost
/// link reads as connecting, after them as out of reach.
pub(crate) fn of_link(host: &str, link: &molf_core::link::Link) -> Option<Entry> {
    let mut entry = activity::of_link::<Key>(host.to_string(), link)?;
    if let What::Host(reason) = entry.what {
        let reason = match host_reason(reason, quick(link)) {
            HostReason::Connected => Reason::Connected,
            HostReason::Connecting => Reason::Connecting,
            HostReason::Away => Reason::Away,
            HostReason::NotPaired => Reason::NotLetIn,
        };
        entry.what = What::Host(reason);
    }
    Some(entry)
}

/// A refusal of `error` to what the person asked: a session that is gone
/// says so whatever was asked of it.
pub(crate) fn refused(error: &molf_proto::CallError, asked: Refused) -> Refused {
    if error.code == molf_proto::ErrorCode::NoSuchSession { Refused::NoSuchSession } else { asked }
}

/// A refusal is a try that did not work, whichever: a selection that moved
/// copied nothing, and the person thinks otherwise until told (D345).
pub(crate) fn refusal(what: Refused) -> Entry {
    Entry::brief(Scope::App, Kind::Failure, What::Refused(what))
}

/// What the person has to do about how a dictation ended: nothing for
/// news, settle the hearer's settings for a missing key or voice off, and
/// the rest did not happen.
pub(crate) fn voice(host: &str, what: Voice) -> Entry {
    let kind = match what {
        Voice::NothingHeard | Voice::TerminalGone => Kind::Note,
        Voice::NoApiKey | Voice::Disabled | Voice::NoMicrophone => Kind::Action,
        Voice::TooLong | Voice::Refused | Voice::Failed => Kind::Failure,
    };
    Entry::brief(Scope::Host(host.to_string()), kind, What::Voice(what))
}

/// An entry as Kotlin draws it, with the names of its host and session;
/// `None` for what the phone never says.
pub(crate) fn shown(
    entry: &Entry,
    host_name: impl Fn(&str) -> Option<String>,
    session_name: impl Fn(&Key) -> Option<String>,
) -> Option<ActivityEntry> {
    let what = match &entry.what {
        What::Host(reason) => ActivityWhat::Host { reason: host_reason(*reason, false) },
        What::Sending { name, files } => ActivityWhat::Sending { name: name.clone(), files: *files },
        What::NotSent { name, why } => {
            ActivityWhat::NotSent { name: name.clone(), unreadable: *why == NotSent::Unreadable }
        }
        What::Voice(voice) => ActivityWhat::Voice {
            trouble: match voice {
                Voice::NothingHeard => VoiceTrouble::NothingHeard,
                Voice::TerminalGone => VoiceTrouble::TerminalGone,
                Voice::NoApiKey => VoiceTrouble::NoApiKey,
                Voice::Disabled => VoiceTrouble::Disabled,
                Voice::TooLong => VoiceTrouble::TooLong,
                Voice::Refused => VoiceTrouble::Refused,
                // The microphone is Kotlin's to ask for: never said here.
                Voice::Failed | Voice::NoMicrophone => VoiceTrouble::Failed,
            },
        },
        What::Refused(refused) => ActivityWhat::Refused {
            call: match refused {
                Refused::Input => RefusedCall::Input,
                Refused::NoSuchSession => RefusedCall::NoSuchSession,
                Refused::SelectionMoved => RefusedCall::SelectionMoved,
                Refused::Copy => RefusedCall::Copy,
                Refused::Rename => RefusedCall::Rename,
                Refused::Stop => RefusedCall::Stop,
                Refused::Spawn => RefusedCall::Spawn,
                Refused::Show => RefusedCall::Show,
            },
        },
        // The window's: a daemon's conditions, folders, the recording
        // pill, words of its own catalogue.
        What::Condition(_) | What::FoldersNotSent | What::Recording | What::Transcribing | What::Words { .. } => {
            return None;
        }
    };
    let acts = entry
        .acts
        .iter()
        .filter_map(|act| match act {
            Act::Retry => Some(ActivityAct::Retry),
            Act::Cancel => Some(ActivityAct::Stop),
            Act::Dismiss => Some(ActivityAct::Dismiss),
            Act::Link(Action::Retry) => Some(ActivityAct::TryAgain),
            Act::Link(Action::Pair) => Some(ActivityAct::PairAgain),
            // Start, Bring and Reopen are the window's (`HostStatus`), and
            // so are a daemon's remedies, its files, settings and log: the
            // phone shows none of the entries that carry them.
            _ => None,
        })
        .collect();
    let host = entry.scope.host();
    let session = match &entry.scope {
        Scope::Session(key) => Some(key),
        _ => None,
    };
    Some(ActivityEntry {
        seq: entry.seq,
        kind: match entry.kind {
            Kind::Note => ActivityKind::Note,
            Kind::Progress => ActivityKind::Progress,
            Kind::Action => ActivityKind::Action,
            Kind::Failure => ActivityKind::Failure,
        },
        what,
        host_name: host.as_deref().and_then(&host_name),
        host,
        session: session.map(|key| key.id),
        session_name: session.and_then(session_name),
        done: entry.progress.map_or(0, |p| p.done),
        total: entry.progress.and_then(|p| p.total),
        acts,
    })
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use molf_core::link::{self, Failure, phone};

    use super::*;

    struct File;
    impl OutgoingFile for File {
        fn name(&self) -> String {
            "shot.png".into()
        }
        fn open(&self) -> Option<u64> {
            Some(10)
        }
        fn read(&self, _max: u32) -> Vec<u8> {
            Vec::new()
        }
        fn finished(&self) {}
    }

    fn feed_with_batch() -> (Feed, u64, Instant) {
        let mut feed = Feed::default();
        let id = feed.batch("h".into(), 3, vec![Arc::new(File), Arc::new(File)]);
        let now = Instant::now();
        assert!(feed.start(id, now).is_some());
        (feed, id, now)
    }

    fn shown_list(feed: &Feed) -> Vec<ActivityEntry> {
        feed.list().iter().filter_map(|e| shown(e, |_| Some("rednite".into()), |_| Some("api".into()))).collect()
    }

    /// A batch is no entry for its first half second; after, one task
    /// whose progress moves in place, with Stop — and the list is told
    /// under a number that grows.
    #[test]
    fn a_long_upload_is_a_task_with_its_progress() {
        let (mut feed, id, now) = feed_with_batch();
        let ((), told) = feed.change(|f| f.sending(id, "shot.png", 2, 10, now + Duration::from_millis(100)));
        assert!(told.list.is_none(), "too soon to show");
        let ((), told) = feed.change(|f| f.sending(id, "shot.png", 4, 10, now + SHOWN_AFTER));
        let (revision, _) = told.list.expect("shown");
        assert!(told.toasts.is_empty(), "a task pops nothing up");
        let list = shown_list(&feed);
        assert_eq!(list.len(), 1);
        let entry = &list[0];
        assert_eq!(entry.kind, ActivityKind::Progress);
        assert_eq!(entry.what, ActivityWhat::Sending { name: "shot.png".into(), files: 2 });
        assert_eq!((entry.done, entry.total), (4, Some(10)));
        assert_eq!(entry.acts, [ActivityAct::Stop]);
        assert_eq!(
            (entry.host_name.as_deref(), entry.session, entry.session_name.as_deref()),
            (Some("rednite"), Some(3), Some("api"))
        );
        let seq = entry.seq;
        let ((), told) = feed.change(|f| f.sending(id, "shot.png", 7, 10, now + SHOWN_AFTER * 2));
        assert!(told.list.expect("moved").0 > revision);
        assert_eq!((shown_list(&feed)[0].seq, shown_list(&feed)[0].done), (seq, 7), "in place");
        // Arrived: the entry goes with the batch.
        let ((), told) = feed.change(|f| f.over(id));
        assert!(told.list.expect("gone").1.is_empty());
    }

    /// A file that did not arrive is a failure the person caused: one
    /// toast with Retry, and the entry stays; Retry sends the same batch
    /// again and takes the entry down.
    #[test]
    fn a_failed_upload_stays_with_retry_and_retry_sends_the_batch_again() {
        let (mut feed, id, _) = feed_with_batch();
        let ((), told) = feed.change(|f| f.not_sent(id, "shot.png", NotSent::Refused));
        assert_eq!(told.toasts.len(), 1, "popped up once");
        let list = shown_list(&feed);
        assert_eq!(list[0].kind, ActivityKind::Failure);
        assert_eq!(list[0].what, ActivityWhat::NotSent { name: "shot.png".into(), unreadable: false });
        assert_eq!(list[0].acts, [ActivityAct::Retry, ActivityAct::Dismiss]);
        let (then, told) = feed.change(|f| f.act(list[0].seq, ActivityAct::Retry));
        assert_eq!(then, Some(Then::Send(id)));
        assert!(told.list.expect("gone").1.is_empty());
        let run = feed.start(id, Instant::now()).expect("the batch is kept for the retry");
        assert_eq!((run.host.as_str(), run.session, run.files.len()), ("h", 3, 2));
        // A failure closed: the batch goes with it.
        feed.not_sent(id, "shot.png", NotSent::Unreadable);
        let seq = feed.list()[0].seq;
        assert_eq!(feed.act(seq, ActivityAct::Dismiss), None);
        assert!(feed.list().is_empty());
        assert!(feed.start(id, Instant::now()).is_none());
    }

    /// Stop raises the batch's flag, which its run asks before every
    /// piece, and the entry goes at once; nothing it says later shows.
    #[test]
    fn stop_cancels_the_batch() {
        let (mut feed, id, now) = feed_with_batch();
        feed.sending(id, "shot.png", 4, 10, now + SHOWN_AFTER);
        let run = feed.start(id, now).unwrap();
        let seq = feed.list()[0].seq;
        assert_eq!(feed.act(seq, ActivityAct::Stop), None);
        assert!(run.stop.load(Ordering::Acquire));
        assert!(feed.list().is_empty());
        feed.sending(id, "shot.png", 6, 10, now + SHOWN_AFTER * 2);
        assert!(feed.list().is_empty(), "a piece in flight does not bring it back");
    }

    /// A refusal and a dictation's news are said once — toasts, never in
    /// the list; their words are the phone's.
    #[test]
    fn refusals_and_news_are_brief() {
        let mut feed = Feed::default();
        let error = molf_proto::CallError::new(molf_proto::ErrorCode::NoSuchSession);
        let ((), told) = feed.change(|f| f.say(refusal(refused(&error, Refused::Rename))));
        assert!(told.list.is_none(), "not listed");
        let toast = shown(&told.toasts[0], |_| None, |_| None).unwrap();
        assert_eq!(
            (toast.kind, toast.what),
            (ActivityKind::Failure, ActivityWhat::Refused { call: RefusedCall::NoSuchSession })
        );
        let ((), told) = feed.change(|f| f.say(voice("h", Voice::NoApiKey)));
        let toast = shown(&told.toasts[0], |_| Some("rednite".into()), |_| None).unwrap();
        assert_eq!(toast.kind, ActivityKind::Action);
        assert_eq!(toast.what, ActivityWhat::Voice { trouble: VoiceTrouble::NoApiKey });
        assert_eq!(toast.host_name.as_deref(), Some("rednite"), "the hearer is named");
        assert!(feed.list().is_empty());
    }

    fn link() -> phone::Link {
        let mut link = phone::Link::new(crate::host::policy());
        link.apply(link::Event::Start);
        link
    }

    /// A host's standing is one entry: "Connecting" through the quick
    /// tries, "Away" with Try now after them, Pair again for a phone no
    /// longer let in, and none once it serves.
    #[test]
    fn a_hosts_standing_is_an_entry() {
        let mut feed = Feed::default();
        let mut link = link();
        let reason = |feed: &Feed| match shown_list(feed).first().map(|e| e.what.clone()) {
            Some(ActivityWhat::Host { reason }) => Some(reason),
            _ => None,
        };
        feed.link("h", of_link("h", &link));
        assert_eq!(reason(&feed), Some(HostReason::Connecting));
        for attempt in 1..=molf_core::retry::QUICK_TRIES {
            link.apply(link::Event::Failed(u64::from(attempt), Failure::NoAnswer, SystemTime::UNIX_EPOCH));
            if attempt < molf_core::retry::QUICK_TRIES {
                feed.link("h", of_link("h", &link));
                assert_eq!(reason(&feed), Some(HostReason::Connecting), "try {attempt}");
                link.apply(link::Event::Fired(link::Timer::Retry(u64::from(attempt)), SystemTime::UNIX_EPOCH));
            }
        }
        feed.link("h", of_link("h", &link));
        assert_eq!(reason(&feed), Some(HostReason::Away));
        let entry = &shown_list(&feed)[0];
        assert_eq!((entry.kind, entry.acts.as_slice()), (ActivityKind::Note, &[ActivityAct::TryAgain][..]));
        assert_eq!(feed.act(entry.seq, ActivityAct::TryAgain), Some(Then::TryHost("h".into())));

        let mut refused = self::link();
        refused.apply(link::Event::Failed(1, Failure::NotLetIn("bad certificate".into()), SystemTime::UNIX_EPOCH));
        feed.link("h", of_link("h", &refused));
        let entry = &shown_list(&feed)[0];
        assert_eq!(entry.what, ActivityWhat::Host { reason: HostReason::NotPaired });
        assert_eq!((entry.kind, entry.acts.as_slice()), (ActivityKind::Action, &[ActivityAct::PairAgain][..]));

        feed.link("h", None);
        assert!(feed.list().is_empty());
    }
}
