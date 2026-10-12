//! Who carries out a service that does not care where it runs (D255):
//! one rule for the window and the phone. Voice is the first such service;
//! summaries of agents or sending notifications may follow, and each would
//! be one more [`Capability`] here, not a rule of its own.
//!
//! The rule (D203, D255): the computer chosen for the service, if one is;
//! else the computer of the session, if the service is on there; else the
//! first one on the line where it is on. "On the line" is part of the rule,
//! not of the caller's question: both clients used to fold it into their
//! own `hears`, and the phone's Kotlin said it a third time.
//!
//! The choice ("Runs on", D214) is offered only when there is something to
//! choose from: the service on in two or more computers — or a choice
//! already made, so that a choice left behind by a computer turned off is
//! never stuck out of sight.

/// A service a daemon may offer that the client may send to any computer.
/// One variant for now; a framework would wait for the second (D255).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// Speech into text (V8): the daemon holds the key and the provider.
    Voice,
}

/// One computer as the rule sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate<K> {
    pub key: K,
    /// On the line now: the service could be asked this moment.
    pub connected: bool,
    /// Voice is on in its `daemon.json`, as last heard (`DaemonState::voice`):
    /// kept while the line is down, so a computer out of reach still
    /// counts among those to choose from.
    pub voice: bool,
}

impl<K> Candidate<K> {
    /// The service is switched on there, reachable or not.
    pub fn offers(&self, capability: Capability) -> bool {
        match capability {
            Capability::Voice => self.voice,
        }
    }

    /// The service could be asked of it now.
    pub fn serves(&self, capability: Capability) -> bool {
        self.connected && self.offers(capability)
    }
}

/// Who carries out `capability` for a session on `near` (D203, D255): the
/// computer `chosen` under Runs on, when it serves; without a choice,
/// `near` when it serves, else the first of `computers` that does.
///
/// A chosen computer that does not serve, or is not among `computers`, is
/// nobody: the person picked it, and their speech is not sent somewhere
/// else behind their back. `None`: the service is not offered — the
/// microphone, for voice.
pub fn provider<K: PartialEq + Clone>(
    capability: Capability,
    chosen: Option<&K>,
    near: Option<&K>,
    computers: &[Candidate<K>],
) -> Option<K> {
    let serving = |key: &K| computers.iter().any(|c| c.key == *key && c.serves(capability));
    if let Some(chosen) = chosen {
        return serving(chosen).then(|| chosen.clone());
    }
    near.filter(|near| serving(near))
        .cloned()
        .or_else(|| computers.iter().find(|c| c.serves(capability)).map(|c| c.key.clone()))
}

/// What the choice means now, for the line under Runs on (assumption 4 of
/// the architecture pass: the sentences stay the service's own; each
/// client words the variant). `None` from [`choice`]: there is nothing to
/// choose, and no row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice<K> {
    /// Nothing chosen: the session's computer, or the first that serves.
    Automatic,
    /// Chosen, and it serves.
    There(K),
    /// Chosen, and not on the line — or not among the computers at all.
    Away(K),
    /// Chosen, on the line, and the service is off there.
    Off(K),
}

/// The Runs on row: shown when `capability` is on in two or more of
/// `computers`, or when a choice is made — see the module's doc — and what
/// the choice means now.
pub fn choice<K: PartialEq + Clone>(
    capability: Capability,
    chosen: Option<&K>,
    computers: &[Candidate<K>],
) -> Option<Choice<K>> {
    let offering = computers.iter().filter(|c| c.offers(capability)).count();
    if offering < 2 && chosen.is_none() {
        return None;
    }
    let Some(chosen) = chosen else { return Some(Choice::Automatic) };
    let key = chosen.clone();
    Some(match computers.iter().find(|c| c.key == *chosen) {
        Some(c) if c.serves(capability) => Choice::There(key),
        Some(c) if c.connected => Choice::Off(key),
        _ => Choice::Away(key),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VOICE: Capability = Capability::Voice;

    fn computer(key: &'static str, connected: bool, voice: bool) -> Candidate<&'static str> {
        Candidate { key, connected, voice }
    }

    /// What happens to the computers and to the choice, one at a time.
    enum Event {
        Connected(&'static str),
        Lost(&'static str),
        VoiceOn(&'static str),
        VoiceOff(&'static str),
        Chosen(Option<&'static str>),
    }

    struct World {
        computers: Vec<Candidate<&'static str>>,
        chosen: Option<&'static str>,
    }

    impl World {
        fn new(keys: &[&'static str]) -> Self {
            World { computers: keys.iter().map(|k| computer(k, false, false)).collect(), chosen: None }
        }

        fn at(&mut self, key: &str) -> &mut Candidate<&'static str> {
            self.computers.iter_mut().find(|c| c.key == key).unwrap()
        }

        fn apply(&mut self, event: Event) {
            match event {
                Event::Connected(k) => self.at(k).connected = true,
                // Voice as last heard stays: the daemon did not say it changed.
                Event::Lost(k) => self.at(k).connected = false,
                Event::VoiceOn(k) => self.at(k).voice = true,
                Event::VoiceOff(k) => self.at(k).voice = false,
                Event::Chosen(k) => self.chosen = k,
            }
        }

        fn provider(&self, near: &'static str) -> Option<&'static str> {
            provider(VOICE, self.chosen.as_ref(), Some(&near), &self.computers)
        }

        fn choice(&self) -> Option<Choice<&'static str>> {
            choice(VOICE, self.chosen.as_ref(), &self.computers)
        }
    }

    /// D203: the choice wins or nobody; without one, the session's own
    /// computer, then the first that serves.
    #[test]
    fn who_carries_it_out() {
        let all = [computer("a", true, false), computer("b", true, true), computer("c", true, true)];
        assert_eq!(provider(VOICE, Some(&"c"), Some(&"b"), &all), Some("c"));
        assert_eq!(provider(VOICE, Some(&"a"), Some(&"b"), &all), None, "chosen, and off there");
        assert_eq!(provider(VOICE, Some(&"z"), Some(&"b"), &all), None, "chosen, and not among them");
        assert_eq!(provider(VOICE, None, Some(&"c"), &all), Some("c"));
        assert_eq!(provider(VOICE, None, Some(&"a"), &all), Some("b"));
        assert_eq!(provider(VOICE, None, None, &all), Some("b"));
        assert_eq!(provider(VOICE, None, None, &all[..1]), None);
    }

    /// "On the line" is the rule's own: a computer with voice on that is out
    /// of reach is passed over, the session's own as much as the chosen one.
    #[test]
    fn out_of_reach_serves_nobody() {
        let mut world = World::new(&["home", "server"]);
        world.apply(Event::VoiceOn("home"));
        world.apply(Event::VoiceOn("server"));
        assert_eq!(world.provider("home"), None, "nothing on the line yet");
        world.apply(Event::Connected("server"));
        assert_eq!(world.provider("home"), Some("server"), "home is out of reach: the first on the line");
        world.apply(Event::Connected("home"));
        assert_eq!(world.provider("home"), Some("home"), "the session's own, now that it is back");
        assert_eq!(world.provider("server"), Some("server"));
        world.apply(Event::Lost("home"));
        assert_eq!(world.provider("home"), Some("server"));
        world.apply(Event::Chosen(Some("home")));
        assert_eq!(world.provider("server"), None, "chosen and away: not sent elsewhere");
        world.apply(Event::Connected("home"));
        assert_eq!(world.provider("server"), Some("home"));
        world.apply(Event::Chosen(None));
        assert_eq!(world.provider("server"), Some("server"));
    }

    /// D255: the row is there only while there is something to choose — or
    /// a choice to undo — and says what the choice means now.
    #[test]
    fn the_row_and_its_sentence() {
        let mut world = World::new(&["home", "laptop", "server"]);
        world.apply(Event::Connected("home"));
        world.apply(Event::Connected("laptop"));
        assert_eq!(world.choice(), None, "voice nowhere");
        world.apply(Event::VoiceOn("home"));
        assert_eq!(world.choice(), None, "one computer with voice: nothing to choose");
        world.apply(Event::VoiceOn("server"));
        assert_eq!(world.choice(), Some(Choice::Automatic), "two, though one is out of reach");
        world.apply(Event::Chosen(Some("server")));
        assert_eq!(world.choice(), Some(Choice::Away("server")));
        world.apply(Event::Connected("server"));
        assert_eq!(world.choice(), Some(Choice::There("server")));
        world.apply(Event::VoiceOff("server"));
        assert_eq!(world.choice(), Some(Choice::Off("server")), "one with voice, and a choice to undo");
        assert_eq!(world.provider("home"), None);
        world.apply(Event::Chosen(None));
        assert_eq!(world.choice(), None, "undone: one with voice again");
        assert_eq!(world.provider("laptop"), Some("home"));
        world.apply(Event::Chosen(Some("gone")));
        assert_eq!(world.choice(), Some(Choice::Away("gone")), "a computer no longer there is out of reach");
    }
}
