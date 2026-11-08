//! Everything molf tells a person beside a terminal's own content (D342):
//! one list of entries, each with what it is about, what the person has to
//! do, and what they can do — as data, so that a daemon's condition, a task
//! of this client and a refused call are drawn by the same code, on every
//! client.
//!
//! An entry is placed by its kind alone: the one button of the window's
//! bar and its list, the phone's icon and sheet. A toast is not a call of
//! its own but a consequence of how long an entry lives and who caused it
//! (`toasts`): no place can forget to pop one up, or pop up the wrong kind.
//! Each source replaces its own entries as a whole, as a daemon's
//! conditions do (D330): no subscriptions, no "take it down when…".
//!
//! The words are each client's (the window's catalogue, the phone's
//! resources); `What` is typed so that every message is a whole variant
//! whose facts go into its fields. The one exception, `What::Words`, is a
//! message a client has already put into words of its own catalogue where
//! it was said — it never crosses to another client.

use std::collections::VecDeque;

pub use molf_proto::activity::Kind;
use molf_proto::{ConditionKind, FilePlace, Remedy};

use crate::{
    link::{Link, LinkState},
    sessions::Key,
    status::{self, Action, Reason},
};

/// What an entry is about: the whole client, a host, or one session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope<K: Key> {
    App,
    Host(K::HostId),
    Session(K),
}

impl<K: Key> Scope<K> {
    /// The host it is about, if any.
    pub fn host(&self) -> Option<K::HostId> {
        match self {
            Scope::App => None,
            Scope::Host(host) => Some(host.clone()),
            Scope::Session(key) => Some(key.host()),
        }
    }
}

/// A file of settings, as a client opens and edits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigFile {
    Settings,
    Keymap,
    /// The window's layout, `windows.json`.
    Layout,
    /// `daemon.json` of the host the entry is about.
    Daemon,
}

/// The setting an entry is about: what a setting's own line reads.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct About {
    pub file: ConfigFile,
    /// The path of the key, as an edit writes it.
    pub key: Vec<String>,
    pub place: Option<FilePlace>,
}

impl About {
    /// A daemon's condition is about its own `daemon.json`, always.
    pub fn of_daemon(about: &molf_proto::About) -> Self {
        Self { file: ConfigFile::Daemon, key: about.key.clone(), place: about.place }
    }
}

/// Who keeps the entry; a source's entries are replaced as a whole.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Source<K: Key> {
    /// How a host stands (was `status::of` and its seven places).
    Link(K::HostId),
    /// A daemon's conditions (D330).
    Conditions(K::HostId),
    /// The client's own file of settings.
    Config(ConfigFile),
    /// A batch of files on its way to a session.
    Upload(u64),
    /// The one dictation there can be (V1).
    Voice,
    /// An update of molf itself.
    Update,
    /// Said once: a refused call, news.
    Said(u64),
}

/// How long an entry stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Life {
    /// As long as its source says so; it leaves by itself.
    WhileTrue,
    /// A failure with something to do: until Retry or a cross.
    UntilDismissed,
    /// A toast and nothing more: never in the list.
    Brief,
    /// A fact said only where it is settled — beside its own setting —
    /// never in the list or on the button (D330): no keyring on a machine
    /// that has none is no news every day.
    InPlace,
}

/// Whether the person caused it just now: only then does a failure pop up
/// as a toast; what comes from the background only changes the button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    Person,
    Background,
}

/// How far a task has come.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub done: u64,
    /// `None` while nobody knows yet.
    pub total: Option<u64>,
    pub unit: Unit,
}

impl Progress {
    /// The share done, `0.0..=1.0`, where the total is known.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.filter(|total| *total > 0)?;
        Some((self.done as f64 / total as f64).clamp(0.0, 1.0) as f32)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Bytes,
    Seconds,
}

/// Why a file did not arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotSent {
    /// It could not be read here.
    Unreadable,
    /// The daemon refused it, or the connection ended under it.
    Refused,
}

/// What did not happen when a dictation ended, or why none could start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voice {
    NothingHeard,
    /// The terminal it was for is gone: the text is in the clipboard.
    TerminalGone,
    NoMicrophone,
    NoApiKey,
    Disabled,
    TooLong,
    /// The speech service refused it.
    Refused,
    /// It could not be sent, or no answer came.
    Failed,
}

/// A call the daemon refused, by what was asked: the same refusal reads
/// differently for a rename and for a keystroke (D91).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    Input,
    NoSuchSession,
    /// The rows moved before the selection was read: nothing was copied
    /// rather than other text (T5).
    SelectionMoved,
    Copy,
    Rename,
    Stop,
    Spawn,
}

/// What an entry says. Every message is a whole variant; its facts go into
/// its fields (L3, L4).
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// How a host stands, when it is not simply connected; the words come
    /// with the facts the client reads from the link itself.
    Host(Reason),
    /// A daemon's condition (D330).
    Condition(ConditionKind),
    /// Files on their way to a session: the file going now, and how many
    /// the batch has.
    Sending {
        name: String,
        files: u32,
    },
    /// A file of a batch did not arrive, and nothing of it was pasted.
    NotSent {
        name: String,
        why: NotSent,
    },
    /// Folders stay behind: a rule, not a failure.
    FoldersNotSent,
    Recording,
    Transcribing,
    Voice(Voice),
    Refused(Refused),
    /// Words a client put together from its own catalogue where they were
    /// said; never sent to another client.
    Words {
        title: Option<String>,
        text: String,
        detail: Option<String>,
    },
}

/// What a button does, as data: carried out by each client in one place,
/// for the entry's scope and source. A daemon's remedy travels as it came
/// and is checked there, so no daemon can reach a client's own files.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// A task again: the batch that did not arrive.
    Retry,
    /// Stop a task under way.
    Cancel,
    /// Close an entry that waits for it.
    Dismiss,
    /// What a host's standing offers.
    Link(Action),
    /// A daemon's remedy for its condition, on the entry's host.
    Remedy(Remedy),
    /// The client's own file, in the person's editor.
    OpenFile(ConfigFile),
    /// The settings where this is set.
    OpenSettings,
    /// The daemon's log of this machine.
    OpenLog,
    /// This machine's daemon, waiting at its start for the keyring's
    /// password window, goes on without history (D337).
    ContinueWithoutHistory,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry<K: Key> {
    pub source: Source<K>,
    pub scope: Scope<K>,
    pub kind: Kind,
    pub life: Life,
    pub cause: Cause,
    pub what: What,
    /// The setting it is about, for the line under that setting.
    pub about: Option<About>,
    pub progress: Option<Progress>,
    /// The first is the main button.
    pub acts: Vec<Act>,
    /// When it was put, in the order of this list: the newer of two of a
    /// kind comes first, and a toast pops up once per put.
    pub seq: u64,
}

impl<K: Key> Entry<K> {
    /// An entry with nothing to do and no progress: the fields that vary
    /// are set on what this returns.
    pub fn new(source: Source<K>, scope: Scope<K>, kind: Kind, what: What) -> Self {
        let life = match kind {
            Kind::Failure => Life::UntilDismissed,
            _ => Life::WhileTrue,
        };
        Entry {
            source,
            scope,
            kind,
            life,
            cause: Cause::Background,
            what,
            about: None,
            progress: None,
            acts: Vec::new(),
            seq: 0,
        }
    }

    /// Something said once, by the person's own doing: a toast, never in
    /// the list.
    pub fn brief(scope: Scope<K>, kind: Kind, what: What) -> Self {
        Entry { life: Life::Brief, cause: Cause::Person, ..Entry::new(Source::Said(0), scope, kind, what) }
    }

    pub fn by_person(self) -> Self {
        Entry { cause: Cause::Person, ..self }
    }

    pub fn with_acts(self, acts: Vec<Act>) -> Self {
        Entry { acts, ..self }
    }

    pub fn with_progress(self, progress: Progress) -> Self {
        Entry { progress: Some(progress), ..self }
    }

    pub fn with_about(self, about: Option<About>) -> Self {
        Entry { about, ..self }
    }

    /// Whether it is in the list and counted on the button.
    pub fn listed(&self) -> bool {
        matches!(self.life, Life::WhileTrue | Life::UntilDismissed)
    }

    /// Whether it is kept at all: a brief one is only a toast.
    fn kept(&self) -> bool {
        self.life != Life::Brief
    }

    /// Whether it pops up once as a toast when put: every brief one, and a
    /// failure the person caused just now.
    fn pops(&self) -> bool {
        self.life == Life::Brief || (self.kind == Kind::Failure && self.cause == Cause::Person)
    }
}

/// What the button shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary<'a, K: Key> {
    /// How many entries of each kind, by `Kind as usize`.
    pub counts: [usize; 4],
    /// The entry it speaks for, when there is only one.
    pub only: Option<&'a Entry<K>>,
    /// The share done of the first task with a known total: the ring.
    pub ring: Option<f32>,
}

impl<K: Key> Summary<'_, K> {
    pub fn count(&self, kind: Kind) -> usize {
        self.counts[kind as usize]
    }

    pub fn is_empty(&self) -> bool {
        self.counts.iter().all(|count| *count == 0)
    }

    /// The most urgent kind there is.
    pub fn worst(&self) -> Option<Kind> {
        [Kind::Failure, Kind::Action, Kind::Progress, Kind::Note].into_iter().find(|kind| self.count(*kind) > 0)
    }
}

/// Every entry there is, and the toasts not yet popped up.
#[derive(Debug, Clone)]
pub struct Activity<K: Key> {
    entries: Vec<Entry<K>>,
    toasts: VecDeque<Entry<K>>,
    seq: u64,
}

impl<K: Key> Default for Activity<K> {
    fn default() -> Self {
        Activity { entries: Vec::new(), toasts: VecDeque::new(), seq: 0 }
    }
}

impl<K: Key> Activity<K> {
    fn stamp(&mut self, mut entry: Entry<K>) -> Entry<K> {
        self.seq += 1;
        entry.seq = self.seq;
        if let Source::Said(0) = entry.source {
            entry.source = Source::Said(self.seq);
        }
        entry
    }

    /// One entry of a source in place of what it had — a task's progress,
    /// a failure in place of the task. The same entry again, a task's
    /// progress aside, changes nothing: no toast pops up twice.
    pub fn put(&mut self, entry: Entry<K>) {
        if let Some(old) = self.entries.iter().find(|old| old.source == entry.source) {
            let same = Entry { seq: old.seq, progress: old.progress, ..entry.clone() };
            if *old == same {
                if let Some(old) = self.entries.iter_mut().find(|old| old.source == entry.source) {
                    old.progress = entry.progress;
                }
                return;
            }
        }
        let entry = self.stamp(entry);
        if entry.pops() {
            self.toasts.push_back(entry.clone());
        }
        self.entries.retain(|old| old.source != entry.source);
        if entry.kept() {
            self.entries.push(entry);
        }
    }

    /// A source's whole set in place of the last: a link's standing, a
    /// daemon's conditions. What was there already keeps its place.
    pub fn set(&mut self, source: &Source<K>, entries: Vec<Entry<K>>) {
        let old: Vec<Entry<K>> = self.entries.iter().filter(|e| &e.source == source).cloned().collect();
        let mut kept = Vec::new();
        for entry in entries {
            debug_assert_eq!(&entry.source, source);
            let known = old.iter().find(|old| Entry { seq: old.seq, progress: old.progress, ..entry.clone() } == **old);
            match known {
                Some(old) => kept.push(Entry { seq: old.seq, ..entry }),
                None => {
                    let entry = self.stamp(entry);
                    if entry.pops() {
                        self.toasts.push_back(entry.clone());
                    }
                    kept.push(entry);
                }
            }
        }
        self.entries.retain(|e| &e.source != source);
        self.entries.extend(kept.into_iter().filter(Entry::kept));
    }

    /// Whatever the source had, gone.
    pub fn clear(&mut self, source: &Source<K>) {
        self.entries.retain(|e| &e.source != source);
        self.toasts.retain(|e| &e.source != source);
    }

    /// Every entry about a host: it went from the client.
    pub fn forget_host(&mut self, host: &K::HostId) {
        self.entries.retain(|e| e.scope.host().as_ref() != Some(host));
    }

    /// A brief entry: a toast, said once.
    pub fn say(&mut self, entry: Entry<K>) {
        let entry = self.stamp(Entry { life: Life::Brief, ..entry });
        self.toasts.push_back(entry);
    }

    pub fn get(&self, source: &Source<K>) -> Option<&Entry<K>> {
        self.entries.iter().find(|e| &e.source == source)
    }

    /// Most urgent first, then newest.
    pub fn list(&self) -> Vec<&Entry<K>> {
        let mut list: Vec<&Entry<K>> = self.entries.iter().filter(|e| e.listed()).collect();
        list.sort_by(|a, b| b.kind.cmp(&a.kind).then(b.seq.cmp(&a.seq)));
        list
    }

    /// Entries about `scope`, most urgent first: what a place that shows
    /// its own reads — a host's page, a setting's line.
    pub fn about<'a>(&'a self, scope: &'a Scope<K>) -> impl Iterator<Item = &'a Entry<K>> + 'a {
        self.all().into_iter().filter(move |e| &e.scope == scope)
    }

    /// Every entry kept, those said only in place too, most urgent first.
    pub fn all(&self) -> Vec<&Entry<K>> {
        let mut all: Vec<&Entry<K>> = self.entries.iter().collect();
        all.sort_by(|a, b| b.kind.cmp(&a.kind).then(b.seq.cmp(&a.seq)));
        all
    }

    pub fn summary(&self) -> Summary<'_, K> {
        let mut counts = [0; 4];
        for entry in self.entries.iter().filter(|e| e.listed()) {
            counts[entry.kind as usize] += 1;
        }
        let list = self.list();
        let only = (list.len() == 1).then(|| list[0]);
        let ring = list.iter().filter(|e| e.kind == Kind::Progress).find_map(|e| e.progress?.fraction());
        Summary { counts, only, ring }
    }

    /// The toasts to pop up, each once.
    pub fn toasts(&mut self) -> Vec<Entry<K>> {
        self.toasts.drain(..).collect()
    }

    /// Whether a toast waits: the client's cue to show them.
    pub fn has_toasts(&self) -> bool {
        !self.toasts.is_empty()
    }
}

/// How a host stands, as an entry — none while it is simply connected.
/// Placement is the client's, not the model's: one entry, drawn in the
/// list, on the host's page, in the window's empty area.
pub fn of_link<K: Key>(host: K::HostId, link: &Link) -> Option<Entry<K>> {
    let standing = status::of(link);
    let kind = standing.need?;
    let acts = standing.action.map(Act::Link).into_iter().collect();
    let mut entry = Entry::new(Source::Link(host.clone()), Scope::Host(host), kind, What::Host(standing.reason));
    // Not the person's doing just now: a failed copy changes the button and
    // pops nothing up — they were not waiting at the screen.
    entry.life = Life::WhileTrue;
    entry.acts = acts;
    if let LinkState::Installing { sent, size, .. } = link.state() {
        entry.progress = Some(Progress { done: *sent, total: (*size > 0).then_some(*size), unit: Unit::Bytes });
    }
    Some(entry)
}

/// A daemon's conditions as entries. A remedy for the daemon's own machine —
/// the keyring's password window — is offered only for this machine's: on
/// another, it would open on a screen nobody here sees (D330).
pub fn of_conditions<K: Key>(host: K::HostId, local: bool, conditions: &[molf_proto::Condition]) -> Vec<Entry<K>> {
    conditions
        .iter()
        .map(|condition| {
            let acts = condition
                .remedies
                .iter()
                .filter(|remedy| local || !here_only(remedy))
                .cloned()
                .map(Act::Remedy)
                .collect();
            let mut entry = Entry::new(
                Source::Conditions(host.clone()),
                Scope::Host(host.clone()),
                condition.need,
                What::Condition(condition.kind.clone()),
            );
            entry.about = condition.about.as_ref().map(About::of_daemon);
            entry.acts = acts;
            if condition.need == Kind::Note {
                entry.life = Life::InPlace;
            }
            entry
        })
        .collect()
}

/// A remedy that acts on the daemon's own machine's screen.
pub fn here_only(remedy: &Remedy) -> bool {
    matches!(remedy, Remedy::UnlockKeyring | Remedy::CreateKeyring)
}

#[cfg(test)]
mod tests {
    use molf_proto::{Condition, SetLabel};

    use super::*;

    type K = (String, u64);

    fn note(source: Source<K>) -> Entry<K> {
        Entry::new(source, Scope::App, Kind::Note, What::Recording)
    }

    /// The list goes most urgent first, then newest; the button counts by
    /// kind and speaks for an entry only when it is alone.
    #[test]
    fn the_list_is_most_urgent_first() {
        let mut activity = Activity::<K>::default();
        activity.put(note(Source::Voice));
        assert_eq!(activity.summary().only.map(|e| &e.source), Some(&Source::Voice));
        activity.put(Entry { kind: Kind::Failure, ..note(Source::Upload(1)) });
        activity.put(Entry { kind: Kind::Progress, ..note(Source::Upload(2)) });
        let order: Vec<_> = activity.list().iter().map(|e| e.source.clone()).collect();
        assert_eq!(order, [Source::Upload(1), Source::Upload(2), Source::Voice]);
        let summary = activity.summary();
        assert_eq!((summary.count(Kind::Failure), summary.count(Kind::Note)), (1, 1));
        assert_eq!(summary.only, None);
        assert_eq!(summary.worst(), Some(Kind::Failure));
    }

    /// A failure the person caused pops up once; one from the background
    /// only changes the button; a brief one is a toast and never listed.
    #[test]
    fn toasts_follow_from_life_and_cause() {
        let mut activity = Activity::<K>::default();
        let failed = Entry { kind: Kind::Failure, ..note(Source::Upload(1)) };
        activity.put(failed.clone());
        assert!(activity.toasts().is_empty(), "from the background");
        activity.put(failed.clone().by_person());
        assert_eq!(activity.toasts().len(), 1);
        activity.put(failed.by_person());
        assert!(activity.toasts().is_empty(), "the same again pops up nothing");
        activity.say(Entry::brief(Scope::App, Kind::Note, What::Voice(Voice::NothingHeard)));
        assert_eq!(activity.toasts().len(), 1);
        assert_eq!(activity.list().len(), 1, "a brief entry is not listed");
    }

    /// A task's progress moves without a new place in the list.
    #[test]
    fn progress_moves_in_place() {
        let mut activity = Activity::<K>::default();
        let task = |done| {
            Entry { kind: Kind::Progress, ..note(Source::Upload(1)) }.with_progress(Progress {
                done,
                total: Some(10),
                unit: Unit::Bytes,
            })
        };
        activity.put(task(1));
        let seq = activity.list()[0].seq;
        activity.put(task(5));
        assert_eq!(activity.list()[0].seq, seq);
        assert_eq!(activity.summary().ring, Some(0.5));
    }

    /// A source's set replaces its last; what stayed keeps its place, and
    /// another source's entries are untouched.
    #[test]
    fn a_set_replaces_its_source_only() {
        let mut activity = Activity::<K>::default();
        let host = "h".to_string();
        let condition = |kind| Condition { kind, need: Kind::Action, about: None, remedies: Vec::new() };
        let source = Source::Conditions(host.clone());
        activity.put(note(Source::Voice));
        activity.set(
            &source,
            of_conditions(
                host.clone(),
                true,
                &[condition(ConditionKind::HistoryKeyringLocked), condition(ConditionKind::HistoryKeyUnusable)],
            ),
        );
        let seq_of = |activity: &Activity<K>| {
            activity
                .list()
                .iter()
                .find(|e| e.what == What::Condition(ConditionKind::HistoryKeyringLocked))
                .map(|e| e.seq)
        };
        let locked = seq_of(&activity);
        activity.set(&source, of_conditions(host, true, &[condition(ConditionKind::HistoryKeyringLocked)]));
        assert_eq!(activity.list().len(), 2);
        assert_eq!(seq_of(&activity), locked);
        activity.set(&source, Vec::new());
        assert_eq!(activity.list().len(), 1);
    }

    /// D330: the keyring's password window is offered only for this
    /// machine's daemon; every other remedy acts on its own host.
    #[test]
    fn unlocking_is_offered_only_for_this_machine() {
        let turn_off = Remedy::Set {
            key: vec!["sessions".into(), "keep_output".into()],
            value: Some(false.into()),
            label: SetLabel::TurnOff,
        };
        let condition = Condition {
            kind: ConditionKind::HistoryKeyringLocked,
            need: Kind::Action,
            about: None,
            remedies: vec![Remedy::UnlockKeyring, Remedy::ShowSetting, turn_off.clone()],
        };
        let acts = |local| of_conditions::<K>("h".into(), local, std::slice::from_ref(&condition))[0].acts.clone();
        assert_eq!(
            acts(true),
            [Act::Remedy(Remedy::UnlockKeyring), Act::Remedy(Remedy::ShowSetting), Act::Remedy(turn_off.clone())]
        );
        assert_eq!(acts(false), [Act::Remedy(Remedy::ShowSetting), Act::Remedy(turn_off)]);
    }
}
