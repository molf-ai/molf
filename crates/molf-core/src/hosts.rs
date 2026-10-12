//! The window's other hosts (D201, D221): which of them it has a link
//! to, against what `hosts` in `settings.json` says, and the changes the
//! window makes to that list itself — a host tried from "Add a
//! host" and adopted, one reached another way, one removed.
//!
//! The list is followed, not kept: whatever the file says wins. But the
//! window's own writes take a while to come back through the file, and a
//! reading of it in between — an earlier write settling, the watch — still
//! says the list as it was. Followed then, it would drop the host just
//! adopted and add back the one just replaced. So a change of the window's
//! own is expected until a reading of the file shows it, as a Kubernetes
//! controller expects its own creations before it trusts its cache again
//! (`ControllerExpectations` of the ReplicaSet controller); a write that
//! fails gives the expectations up, and the file wins again.
//!
//! For the same reason a change is made to the file as last read with the
//! window's expected changes laid over it — the destinations it added in, those it
//! removed out — not to the reading alone: made to the reading, an adoption
//! and a removal before either is read back would write the second over the
//! first, and the file would lose the adopted host while the window kept
//! its link. Nor to the list the window last wrote: a hand edit saved before
//! that write was read back would then be written over by the next change.
//!
//! The window only: the phone's hosts are the ones it paired, kept in
//! its own store. This machine is not here — it is not in `hosts`.

use std::collections::{BTreeMap, BTreeSet};

/// A host, in the window's numbering (the layout's).
pub type HostId = u16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// What `settings.json` says now: `hosts` and `voice.host`.
    Configured { hosts: Vec<String>, voice_host: Option<String> },
    /// "Add a host": a link to `destination`, not one of `hosts` yet.
    Try(String),
    /// The host tried answered: into `hosts` — in the place of
    /// `replacing`, when it is a new way to reach that one — and, with a
    /// `name`, so called in its own `daemon.json` (D218).
    Adopt { host: HostId, replacing: Option<HostId>, name: Option<String> },
    /// The person gave up on a host being tried.
    GiveUp(HostId),
    /// "Remove": out of `hosts`.
    Remove(HostId),
    /// A write of `settings.json` the window asked for failed: what it
    /// wrote is not there, and the file is followed as it is.
    WriteFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// A link to `destination`, numbered `host`; with `trial`, tried before it
    /// is written down (D221).
    Add { host: HostId, destination: String, trial: bool },
    /// The link and everything of the host go.
    Drop(HostId),
    /// The tried host is one of the window's now (its link's
    /// `Adopted`), to be called `name` there.
    Adopted { host: HostId, name: Option<String> },
    /// Write `hosts` so.
    WriteHosts(Vec<String>),
    /// Write `voice.host` so: the host chosen to hear was reached
    /// another way.
    WriteVoiceHost(String),
}

#[derive(Debug, Clone)]
struct Entry {
    destination: String,
    trial: bool,
}

pub struct Hosts {
    links: BTreeMap<HostId, Entry>,
    next: HostId,
    /// The file as last read.
    configured: Vec<String>,
    /// The list as the window last wrote it, while a reading has not shown
    /// all its own changes yet: where the destinations it added stand.
    written: Option<Vec<String>>,
    voice_host: Option<String>,
    /// Hosts written into `hosts` by the window, until a reading shows
    /// them: not dropped meanwhile.
    adding: BTreeSet<String>,
    /// Hosts written out of it, until a reading shows them gone: not added
    /// back meanwhile.
    removing: BTreeSet<String>,
}

impl Hosts {
    /// Numbered from `first`: what comes before is the window's own.
    pub fn new(first: HostId) -> Self {
        Hosts {
            links: BTreeMap::new(),
            next: first,
            configured: Vec::new(),
            written: None,
            voice_host: None,
            adding: BTreeSet::new(),
            removing: BTreeSet::new(),
        }
    }

    /// The host `ssh` knows by `destination`, if the window has a link to it.
    pub fn named(&self, destination: &str) -> Option<HostId> {
        self.links.iter().find(|(_, e)| e.destination == destination).map(|(c, _)| *c)
    }

    pub fn destination(&self, host: HostId) -> Option<&str> {
        self.links.get(&host).map(|e| e.destination.as_str())
    }

    pub fn trial(&self, host: HostId) -> bool {
        self.links.get(&host).is_some_and(|e| e.trial)
    }

    pub fn apply(&mut self, event: Event) -> Vec<Effect> {
        let mut out = Vec::new();
        match event {
            Event::Configured { hosts, voice_host } => {
                self.configured = hosts;
                self.voice_host = voice_host;
                self.follow(&mut out);
            }
            Event::Try(destination) => {
                let destination = destination.trim().to_string();
                if !destination.is_empty() && self.named(&destination).is_none() {
                    self.add(destination, true, &mut out);
                }
            }
            Event::Adopt { host, replacing, name } => self.adopt(host, replacing, name, &mut out),
            Event::GiveUp(host) => {
                if self.trial(host) {
                    self.links.remove(&host);
                    out.push(Effect::Drop(host));
                }
            }
            Event::Remove(host) => {
                // Already gone — taken out of the file while a picker that
                // named it was open: nothing to do.
                let Some(destination) = self.destination(host).map(str::to_string) else { return out };
                let list = self.base();
                let named = list.iter().any(|n| n.trim() == destination);
                let left: Vec<String> = list.into_iter().filter(|n| n.trim() != destination).collect();
                // The link goes once the file says so, as for any edit of it;
                // until then the removal is expected, so that a later change
                // is made without it.
                if named {
                    self.adding.remove(&destination);
                    self.removing.insert(destination);
                }
                self.write(left, &mut out);
            }
            Event::WriteFailed => {
                self.adding.clear();
                self.removing.clear();
                self.written = None;
                self.follow(&mut out);
            }
        }
        out
    }

    /// Every destination the file names, once, without the blanks.
    fn wanted(&self) -> Vec<String> {
        let mut wanted: Vec<String> = Vec::new();
        for name in &self.configured {
            let name = name.trim().to_string();
            if !name.is_empty() && !wanted.contains(&name) {
                wanted.push(name);
            }
        }
        wanted
    }

    /// A link for every host the file names and none for one it no
    /// longer does — but for the window's own writes not read back yet.
    fn follow(&mut self, out: &mut Vec<Effect>) {
        let wanted = self.wanted();
        // Seen in the file as written: expected no more.
        self.adding.retain(|destination| !wanted.contains(destination));
        self.removing.retain(|destination| wanted.contains(destination));
        if self.adding.is_empty() && self.removing.is_empty() {
            self.written = None;
        }
        let gone: Vec<HostId> = self
            .links
            .iter()
            .filter(|(_, e)| !e.trial && !wanted.contains(&e.destination) && !self.adding.contains(&e.destination))
            .map(|(c, _)| *c)
            .collect();
        for host in gone {
            self.links.remove(&host);
            out.push(Effect::Drop(host));
        }
        for destination in wanted {
            if self.named(&destination).is_none() && !self.removing.contains(&destination) {
                self.add(destination, false, out);
            }
        }
    }

    /// The list a change of the window's own is made to: the file as last
    /// read, without the destinations the window expects gone and with those it
    /// expects in. Neither the reading alone (it may not show an earlier
    /// write yet) nor the last write alone (the person may have saved the
    /// file since): the reading carries the person's edits, the
    /// expectations carry the window's.
    fn base(&self) -> Vec<String> {
        let mut list: Vec<String> =
            self.configured.iter().filter(|n| !self.removing.contains(n.trim())).cloned().collect();
        let Some(written) = &self.written else { return list };
        // An added destination not in the reading goes where the window wrote it:
        // after the nearest destination before it there that the list still has.
        for (at, destination) in written.iter().enumerate() {
            let destination = destination.trim();
            if !self.adding.contains(destination) || list.iter().any(|n| n.trim() == destination) {
                continue;
            }
            let after =
                written[..at].iter().rev().find_map(|before| list.iter().rposition(|n| n.trim() == before.trim()));
            list.insert(after.map_or(0, |i| i + 1), destination.to_string());
        }
        list
    }

    fn write(&mut self, list: Vec<String>, out: &mut Vec<Effect>) {
        self.written = Some(list.clone());
        out.push(Effect::WriteHosts(list));
    }

    fn add(&mut self, destination: String, trial: bool, out: &mut Vec<Effect>) {
        let host = self.next;
        self.next += 1;
        self.links.insert(host, Entry { destination: destination.clone(), trial });
        out.push(Effect::Add { host, destination, trial });
    }

    fn adopt(&mut self, host: HostId, replacing: Option<HostId>, name: Option<String>, out: &mut Vec<Effect>) {
        let Some(entry) = self.links.get_mut(&host).filter(|e| e.trial) else { return };
        entry.trial = false;
        let destination = entry.destination.clone();
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        out.push(Effect::Adopted { host, name });
        self.removing.remove(&destination);
        self.adding.insert(destination.clone());
        let mut list = self.base();
        let old = replacing.and_then(|old| Some((old, self.destination(old)?.to_string())));
        match old {
            Some((old, old_destination)) => {
                for entry in &mut list {
                    if entry.trim() == old_destination {
                        *entry = destination.clone();
                    }
                }
                self.write(list, out);
                if self.voice_host.as_deref() == Some(old_destination.as_str()) {
                    out.push(Effect::WriteVoiceHost(destination));
                }
                self.removing.insert(old_destination);
                self.links.remove(&old);
                out.push(Effect::Drop(old));
            }
            None => {
                list.push(destination);
                self.write(list, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured(hosts: &[&str]) -> Event {
        Event::Configured { hosts: hosts.iter().map(|c| c.to_string()).collect(), voice_host: None }
    }

    fn added(effects: &[Effect]) -> Vec<(HostId, &str)> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Add { host, destination, .. } => Some((*host, destination.as_str())),
                _ => None,
            })
            .collect()
    }

    /// The file is followed: a link per destination named once, blanks and repeats
    /// aside; a destination taken out takes its link.
    #[test]
    fn the_file_is_followed() {
        let mut c = Hosts::new(1);
        let effects = c.apply(configured(&["a", " a ", "", "b"]));
        assert_eq!(added(&effects), [(1, "a"), (2, "b")]);
        assert_eq!(c.apply(configured(&["b"])), [Effect::Drop(1)]);
        assert_eq!(c.apply(configured(&["b"])), []);
    }

    /// A tried host is not dropped for not being in the file; adopted,
    /// it is written there.
    #[test]
    fn a_tried_host_is_adopted() {
        let mut c = Hosts::new(1);
        c.apply(configured(&["a"]));
        let effects = c.apply(Event::Try("devbox".into()));
        assert_eq!(effects, [Effect::Add { host: 2, destination: "devbox".into(), trial: true }]);
        assert_eq!(c.apply(Event::Try("devbox".into())), [], "tried already");
        assert_eq!(c.apply(configured(&["a"])), [], "a trial is not the file's");
        let effects = c.apply(Event::Adopt { host: 2, replacing: None, name: Some(" studio ".into()) });
        assert_eq!(
            effects,
            [
                Effect::Adopted { host: 2, name: Some("studio".into()) },
                Effect::WriteHosts(vec!["a".into(), "devbox".into()])
            ]
        );
        assert!(!c.trial(2));
    }

    /// The race: an earlier write settles, or the watch reads the file,
    /// before the adoption is in it. The adopted link stays, and the one it
    /// replaced does not come back, until the file shows the write.
    #[test]
    fn a_reading_older_than_the_windows_own_write_changes_nothing() {
        let mut c = Hosts::new(1);
        c.apply(Event::Configured { hosts: vec!["devbox".into()], voice_host: Some("devbox".into()) });
        c.apply(Event::Try("root@10.0.0.7".into()));
        let effects = c.apply(Event::Adopt { host: 2, replacing: Some(1), name: None });
        assert!(effects.contains(&Effect::WriteHosts(vec!["root@10.0.0.7".into()])));
        assert!(effects.contains(&Effect::WriteVoiceHost("root@10.0.0.7".into())));
        assert!(effects.contains(&Effect::Drop(1)));

        // The file as it was.
        assert_eq!(c.apply(configured(&["devbox"])), [], "neither dropped nor added back");
        // The write read back: as the file says from now on.
        assert_eq!(c.apply(configured(&["root@10.0.0.7"])), []);
        assert_eq!(
            c.apply(configured(&["devbox"])),
            [Effect::Drop(2), Effect::Add { host: 3, destination: "devbox".into(), trial: false }]
        );
    }

    /// A write that failed is not there: the file wins at once.
    #[test]
    fn a_failed_write_gives_the_expectation_up() {
        let mut c = Hosts::new(1);
        c.apply(configured(&[]));
        c.apply(Event::Try("devbox".into()));
        c.apply(Event::Adopt { host: 1, replacing: None, name: None });
        assert_eq!(c.apply(Event::WriteFailed), [Effect::Drop(1)]);
    }

    /// Remove writes the file; the link goes when the file says so, and a
    /// host already gone is nothing.
    #[test]
    fn remove_goes_through_the_file() {
        let mut c = Hosts::new(1);
        c.apply(configured(&["a", "b"]));
        assert_eq!(c.apply(Event::Remove(1)), [Effect::WriteHosts(vec!["b".into()])]);
        assert_eq!(c.apply(configured(&["b"])), [Effect::Drop(1)]);
        assert_eq!(c.apply(Event::Remove(1)), []);
    }

    /// Two changes before either is read back: the second is made to the
    /// first as written, not to the file as last read — the adopted
    /// host is not written out by the removal after it.
    #[test]
    fn a_second_change_builds_on_the_first_write() {
        let mut c = Hosts::new(1);
        c.apply(configured(&["a", "b"]));
        c.apply(Event::Try("devbox".into()));
        c.apply(Event::Adopt { host: 3, replacing: None, name: None });
        let effects = c.apply(Event::Remove(1));
        assert_eq!(effects, [Effect::WriteHosts(vec!["b".into(), "devbox".into()])]);
        // The older reading, then each write read back in turn.
        assert_eq!(c.apply(configured(&["a", "b"])), []);
        assert_eq!(c.apply(configured(&["a", "b", "devbox"])), []);
        assert_eq!(c.apply(configured(&["b", "devbox"])), [Effect::Drop(1)]);
        // Everything read back: the next change is made to the file again.
        assert_eq!(c.apply(Event::Remove(2)), [Effect::WriteHosts(vec!["devbox".into()])]);
    }

    /// The person saves the file while the window's write is not read back
    /// yet: the next change keeps the person's edit as well as the window's
    /// own adoption.
    #[test]
    fn a_hand_edit_before_the_write_is_read_back_is_kept() {
        let mut c = Hosts::new(1);
        c.apply(configured(&["a", "b"]));
        c.apply(Event::Try("devbox".into()));
        c.apply(Event::Adopt { host: 3, replacing: None, name: None });
        // Saved by hand over the file before the adoption: `c` in, the
        // window's `devbox` not (yet) there.
        assert_eq!(added(&c.apply(configured(&["a", "b", "c"]))), [(4, "c")]);
        let effects = c.apply(Event::Remove(2));
        assert_eq!(effects, [Effect::WriteHosts(vec!["a".into(), "devbox".into(), "c".into()])]);
    }

    /// A host adopted in the place of another keeps that place in the
    /// next write too, while the reading still names the old one.
    #[test]
    fn a_replacement_keeps_its_place_until_read_back() {
        let mut c = Hosts::new(1);
        c.apply(configured(&["a", "b", "c"]));
        c.apply(Event::Try("new".into()));
        c.apply(Event::Adopt { host: 4, replacing: Some(2), name: None });
        let effects = c.apply(Event::Remove(1));
        assert_eq!(effects, [Effect::WriteHosts(vec!["new".into(), "c".into()])]);
    }
}
