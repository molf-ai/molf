//! The window's other computers (D201, D221): which of them it has a line
//! to, against what `computers` in `settings.json` says, and the changes the
//! window makes to that list itself — a computer tried from "Add a
//! computer" and adopted, one reached another way, one removed.
//!
//! The list is followed, not kept: whatever the file says wins. But the
//! window's own writes take a while to come back through the file, and a
//! reading of it in between — an earlier write settling, the watch — still
//! says the list as it was. Followed then, it would drop the computer just
//! adopted and add back the one just replaced. So a change of the window's
//! own is expected until a reading of the file shows it, as a Kubernetes
//! controller expects its own creations before it trusts its cache again
//! (`ControllerExpectations` of the ReplicaSet controller); a write that
//! fails gives the expectations up, and the file wins again.
//!
//! For the same reason a change is made to the file as last read with the
//! window's expected changes laid over it — the hosts it added in, those it
//! removed out — not to the reading alone: made to the reading, an adoption
//! and a removal before either is read back would write the second over the
//! first, and the file would lose the adopted computer while the window kept
//! its line. Nor to the list the window last wrote: a hand edit saved before
//! that write was read back would then be written over by the next change.
//!
//! The window only: the phone's computers are the ones it paired, kept in
//! its own store. This machine is not here — it is not in `computers`.

use std::collections::{BTreeMap, BTreeSet};

/// A computer, in the window's numbering (the layout's).
pub type Computer = u16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// What `settings.json` says now: `computers` and `voice.host`.
    Configured { computers: Vec<String>, voice_host: Option<String> },
    /// "Add a computer": a line to `host`, not one of `computers` yet.
    Try(String),
    /// The computer tried answered: into `computers` — in the place of
    /// `replacing`, when it is a new way to reach that one — and, with a
    /// `name`, so called in its own `daemon.json` (D218).
    Adopt { computer: Computer, replacing: Option<Computer>, name: Option<String> },
    /// The person gave up on a computer being tried.
    GiveUp(Computer),
    /// "Remove": out of `computers`.
    Remove(Computer),
    /// A write of `settings.json` the window asked for failed: what it
    /// wrote is not there, and the file is followed as it is.
    WriteFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// A line to `host`, numbered `computer`; with `trial`, tried before it
    /// is written down (D221).
    Add { computer: Computer, host: String, trial: bool },
    /// The line and everything of the computer go.
    Drop(Computer),
    /// The tried computer is one of the window's now (its line's
    /// `Adopted`), to be called `name` there.
    Adopted { computer: Computer, name: Option<String> },
    /// Write `computers` so.
    WriteComputers(Vec<String>),
    /// Write `voice.host` so: the computer chosen to hear was reached
    /// another way.
    WriteVoiceHost(String),
}

#[derive(Debug, Clone)]
struct Entry {
    host: String,
    trial: bool,
}

pub struct Computers {
    lines: BTreeMap<Computer, Entry>,
    next: Computer,
    /// The file as last read.
    configured: Vec<String>,
    /// The list as the window last wrote it, while a reading has not shown
    /// all its own changes yet: where the hosts it added stand.
    written: Option<Vec<String>>,
    voice_host: Option<String>,
    /// Hosts written into `computers` by the window, until a reading shows
    /// them: not dropped meanwhile.
    adding: BTreeSet<String>,
    /// Hosts written out of it, until a reading shows them gone: not added
    /// back meanwhile.
    removing: BTreeSet<String>,
}

impl Computers {
    /// Numbered from `first`: what comes before is the window's own.
    pub fn new(first: Computer) -> Self {
        Computers {
            lines: BTreeMap::new(),
            next: first,
            configured: Vec::new(),
            written: None,
            voice_host: None,
            adding: BTreeSet::new(),
            removing: BTreeSet::new(),
        }
    }

    /// The computer `ssh` knows by `host`, if the window has a line to it.
    pub fn named(&self, host: &str) -> Option<Computer> {
        self.lines.iter().find(|(_, e)| e.host == host).map(|(c, _)| *c)
    }

    pub fn host(&self, computer: Computer) -> Option<&str> {
        self.lines.get(&computer).map(|e| e.host.as_str())
    }

    pub fn trial(&self, computer: Computer) -> bool {
        self.lines.get(&computer).is_some_and(|e| e.trial)
    }

    pub fn apply(&mut self, event: Event) -> Vec<Effect> {
        let mut out = Vec::new();
        match event {
            Event::Configured { computers, voice_host } => {
                self.configured = computers;
                self.voice_host = voice_host;
                self.follow(&mut out);
            }
            Event::Try(host) => {
                let host = host.trim().to_string();
                if !host.is_empty() && self.named(&host).is_none() {
                    self.add(host, true, &mut out);
                }
            }
            Event::Adopt { computer, replacing, name } => self.adopt(computer, replacing, name, &mut out),
            Event::GiveUp(computer) => {
                if self.trial(computer) {
                    self.lines.remove(&computer);
                    out.push(Effect::Drop(computer));
                }
            }
            Event::Remove(computer) => {
                // Already gone — taken out of the file while a picker that
                // named it was open: nothing to do.
                let Some(host) = self.host(computer).map(str::to_string) else { return out };
                let list = self.base();
                let named = list.iter().any(|n| n.trim() == host);
                let left: Vec<String> = list.into_iter().filter(|n| n.trim() != host).collect();
                // The line goes once the file says so, as for any edit of it;
                // until then the removal is expected, so that a later change
                // is made without it.
                if named {
                    self.adding.remove(&host);
                    self.removing.insert(host);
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

    /// Every host the file names, once, without the blanks.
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

    /// A line for every computer the file names and none for one it no
    /// longer does — but for the window's own writes not read back yet.
    fn follow(&mut self, out: &mut Vec<Effect>) {
        let wanted = self.wanted();
        // Seen in the file as written: expected no more.
        self.adding.retain(|host| !wanted.contains(host));
        self.removing.retain(|host| wanted.contains(host));
        if self.adding.is_empty() && self.removing.is_empty() {
            self.written = None;
        }
        let gone: Vec<Computer> = self
            .lines
            .iter()
            .filter(|(_, e)| !e.trial && !wanted.contains(&e.host) && !self.adding.contains(&e.host))
            .map(|(c, _)| *c)
            .collect();
        for computer in gone {
            self.lines.remove(&computer);
            out.push(Effect::Drop(computer));
        }
        for host in wanted {
            if self.named(&host).is_none() && !self.removing.contains(&host) {
                self.add(host, false, out);
            }
        }
    }

    /// The list a change of the window's own is made to: the file as last
    /// read, without the hosts the window expects gone and with those it
    /// expects in. Neither the reading alone (it may not show an earlier
    /// write yet) nor the last write alone (the person may have saved the
    /// file since): the reading carries the person's edits, the
    /// expectations carry the window's.
    fn base(&self) -> Vec<String> {
        let mut list: Vec<String> =
            self.configured.iter().filter(|n| !self.removing.contains(n.trim())).cloned().collect();
        let Some(written) = &self.written else { return list };
        // An added host not in the reading goes where the window wrote it:
        // after the nearest host before it there that the list still has.
        for (at, host) in written.iter().enumerate() {
            let host = host.trim();
            if !self.adding.contains(host) || list.iter().any(|n| n.trim() == host) {
                continue;
            }
            let after =
                written[..at].iter().rev().find_map(|before| list.iter().rposition(|n| n.trim() == before.trim()));
            list.insert(after.map_or(0, |i| i + 1), host.to_string());
        }
        list
    }

    fn write(&mut self, list: Vec<String>, out: &mut Vec<Effect>) {
        self.written = Some(list.clone());
        out.push(Effect::WriteComputers(list));
    }

    fn add(&mut self, host: String, trial: bool, out: &mut Vec<Effect>) {
        let computer = self.next;
        self.next += 1;
        self.lines.insert(computer, Entry { host: host.clone(), trial });
        out.push(Effect::Add { computer, host, trial });
    }

    fn adopt(&mut self, computer: Computer, replacing: Option<Computer>, name: Option<String>, out: &mut Vec<Effect>) {
        let Some(entry) = self.lines.get_mut(&computer).filter(|e| e.trial) else { return };
        entry.trial = false;
        let host = entry.host.clone();
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        out.push(Effect::Adopted { computer, name });
        self.removing.remove(&host);
        self.adding.insert(host.clone());
        let mut list = self.base();
        let old = replacing.and_then(|old| Some((old, self.host(old)?.to_string())));
        match old {
            Some((old, old_host)) => {
                for entry in &mut list {
                    if entry.trim() == old_host {
                        *entry = host.clone();
                    }
                }
                self.write(list, out);
                if self.voice_host.as_deref() == Some(old_host.as_str()) {
                    out.push(Effect::WriteVoiceHost(host));
                }
                self.removing.insert(old_host);
                self.lines.remove(&old);
                out.push(Effect::Drop(old));
            }
            None => {
                list.push(host);
                self.write(list, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured(computers: &[&str]) -> Event {
        Event::Configured { computers: computers.iter().map(|c| c.to_string()).collect(), voice_host: None }
    }

    fn added(effects: &[Effect]) -> Vec<(Computer, &str)> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Add { computer, host, .. } => Some((*computer, host.as_str())),
                _ => None,
            })
            .collect()
    }

    /// The file is followed: a line per host named once, blanks and repeats
    /// aside; a host taken out takes its line.
    #[test]
    fn the_file_is_followed() {
        let mut c = Computers::new(1);
        let effects = c.apply(configured(&["a", " a ", "", "b"]));
        assert_eq!(added(&effects), [(1, "a"), (2, "b")]);
        assert_eq!(c.apply(configured(&["b"])), [Effect::Drop(1)]);
        assert_eq!(c.apply(configured(&["b"])), []);
    }

    /// A tried computer is not dropped for not being in the file; adopted,
    /// it is written there.
    #[test]
    fn a_tried_computer_is_adopted() {
        let mut c = Computers::new(1);
        c.apply(configured(&["a"]));
        let effects = c.apply(Event::Try("devbox".into()));
        assert_eq!(effects, [Effect::Add { computer: 2, host: "devbox".into(), trial: true }]);
        assert_eq!(c.apply(Event::Try("devbox".into())), [], "tried already");
        assert_eq!(c.apply(configured(&["a"])), [], "a trial is not the file's");
        let effects = c.apply(Event::Adopt { computer: 2, replacing: None, name: Some(" studio ".into()) });
        assert_eq!(
            effects,
            [
                Effect::Adopted { computer: 2, name: Some("studio".into()) },
                Effect::WriteComputers(vec!["a".into(), "devbox".into()])
            ]
        );
        assert!(!c.trial(2));
    }

    /// The race: an earlier write settles, or the watch reads the file,
    /// before the adoption is in it. The adopted line stays, and the one it
    /// replaced does not come back, until the file shows the write.
    #[test]
    fn a_reading_older_than_the_windows_own_write_changes_nothing() {
        let mut c = Computers::new(1);
        c.apply(Event::Configured { computers: vec!["devbox".into()], voice_host: Some("devbox".into()) });
        c.apply(Event::Try("root@10.0.0.7".into()));
        let effects = c.apply(Event::Adopt { computer: 2, replacing: Some(1), name: None });
        assert!(effects.contains(&Effect::WriteComputers(vec!["root@10.0.0.7".into()])));
        assert!(effects.contains(&Effect::WriteVoiceHost("root@10.0.0.7".into())));
        assert!(effects.contains(&Effect::Drop(1)));

        // The file as it was.
        assert_eq!(c.apply(configured(&["devbox"])), [], "neither dropped nor added back");
        // The write read back: as the file says from now on.
        assert_eq!(c.apply(configured(&["root@10.0.0.7"])), []);
        assert_eq!(
            c.apply(configured(&["devbox"])),
            [Effect::Drop(2), Effect::Add { computer: 3, host: "devbox".into(), trial: false }]
        );
    }

    /// A write that failed is not there: the file wins at once.
    #[test]
    fn a_failed_write_gives_the_expectation_up() {
        let mut c = Computers::new(1);
        c.apply(configured(&[]));
        c.apply(Event::Try("devbox".into()));
        c.apply(Event::Adopt { computer: 1, replacing: None, name: None });
        assert_eq!(c.apply(Event::WriteFailed), [Effect::Drop(1)]);
    }

    /// Remove writes the file; the line goes when the file says so, and a
    /// computer already gone is nothing.
    #[test]
    fn remove_goes_through_the_file() {
        let mut c = Computers::new(1);
        c.apply(configured(&["a", "b"]));
        assert_eq!(c.apply(Event::Remove(1)), [Effect::WriteComputers(vec!["b".into()])]);
        assert_eq!(c.apply(configured(&["b"])), [Effect::Drop(1)]);
        assert_eq!(c.apply(Event::Remove(1)), []);
    }

    /// Two changes before either is read back: the second is made to the
    /// first as written, not to the file as last read — the adopted
    /// computer is not written out by the removal after it.
    #[test]
    fn a_second_change_builds_on_the_first_write() {
        let mut c = Computers::new(1);
        c.apply(configured(&["a", "b"]));
        c.apply(Event::Try("devbox".into()));
        c.apply(Event::Adopt { computer: 3, replacing: None, name: None });
        let effects = c.apply(Event::Remove(1));
        assert_eq!(effects, [Effect::WriteComputers(vec!["b".into(), "devbox".into()])]);
        // The older reading, then each write read back in turn.
        assert_eq!(c.apply(configured(&["a", "b"])), []);
        assert_eq!(c.apply(configured(&["a", "b", "devbox"])), []);
        assert_eq!(c.apply(configured(&["b", "devbox"])), [Effect::Drop(1)]);
        // Everything read back: the next change is made to the file again.
        assert_eq!(c.apply(Event::Remove(2)), [Effect::WriteComputers(vec!["devbox".into()])]);
    }

    /// The person saves the file while the window's write is not read back
    /// yet: the next change keeps the person's edit as well as the window's
    /// own adoption.
    #[test]
    fn a_hand_edit_before_the_write_is_read_back_is_kept() {
        let mut c = Computers::new(1);
        c.apply(configured(&["a", "b"]));
        c.apply(Event::Try("devbox".into()));
        c.apply(Event::Adopt { computer: 3, replacing: None, name: None });
        // Saved by hand over the file before the adoption: `c` in, the
        // window's `devbox` not (yet) there.
        assert_eq!(added(&c.apply(configured(&["a", "b", "c"]))), [(4, "c")]);
        let effects = c.apply(Event::Remove(2));
        assert_eq!(effects, [Effect::WriteComputers(vec!["a".into(), "devbox".into(), "c".into()])]);
    }

    /// A computer adopted in the place of another keeps that place in the
    /// next write too, while the reading still names the old one.
    #[test]
    fn a_replacement_keeps_its_place_until_read_back() {
        let mut c = Computers::new(1);
        c.apply(configured(&["a", "b", "c"]));
        c.apply(Event::Try("new".into()));
        c.apply(Event::Adopt { computer: 4, replacing: Some(2), name: None });
        let effects = c.apply(Event::Remove(1));
        assert_eq!(effects, [Effect::WriteComputers(vec!["new".into(), "c".into()])]);
    }
}
