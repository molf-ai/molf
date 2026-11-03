//! A keyring in memory, for tests here and in the daemon: every answer a
//! real one can give, on demand. Built only for tests (the `testing`
//! feature): a release daemon has no keyring that answers what it is told.

use std::sync::Mutex;
use std::time::Duration;

use super::{Failure, Key, KeyStore, Keys, Lookup, UnlockError};

/// What [`MemoryKeys`] answers to a lookup.
#[derive(Debug, Clone)]
pub enum Answer {
    Holds(Key),
    Empty,
    Locked,
    /// Locked, with this key inside: an unlock opens it, as a person's
    /// keyring after a reboot.
    LockedOver(Key),
    /// A service without a default collection: an unlock creates one.
    NoCollection,
    NoStore,
    Failed,
    /// Answers as the inner answer, but only after this long.
    Slow(Duration, Box<Answer>),
}

struct State {
    answer: Answer,
    created: usize,
    looks: usize,
    unlocks: usize,
    unlock: Result<(), UnlockError>,
    /// How long an unlock takes: a person at the password window.
    unlock_takes: Duration,
}

pub struct MemoryKeys {
    state: Mutex<State>,
}

impl MemoryKeys {
    pub fn new(answer: Answer) -> Self {
        Self {
            state: Mutex::new(State {
                answer,
                created: 0,
                looks: 0,
                unlocks: 0,
                unlock: Ok(()),
                unlock_takes: Duration::ZERO,
            }),
        }
    }

    pub fn holding(key: Key) -> Self {
        Self::new(Answer::Holds(key))
    }

    /// Change what it answers from now on: lock it, empty it.
    pub fn answer(&self, answer: Answer) {
        self.state.lock().unwrap().answer = answer;
    }

    /// How the next unlocks end; a successful one opens a locked store.
    pub fn unlock_ends(&self, result: Result<(), UnlockError>) {
        self.state.lock().unwrap().unlock = result;
    }

    /// How long the next unlocks take to be answered.
    pub fn unlock_takes(&self, time: Duration) {
        self.state.lock().unwrap().unlock_takes = time;
    }

    /// How many unlocks were asked for.
    pub fn unlocks(&self) -> usize {
        self.state.lock().unwrap().unlocks
    }

    /// How many times it was asked.
    pub fn looks(&self) -> usize {
        self.state.lock().unwrap().looks
    }

    /// How many keys were created in it.
    pub fn created(&self) -> usize {
        self.state.lock().unwrap().created
    }
}

impl KeyStore for MemoryKeys {
    fn lookup(&self) -> Lookup {
        let mut answer = {
            let mut state = self.state.lock().unwrap();
            state.looks += 1;
            state.answer.clone()
        };
        while let Answer::Slow(delay, inner) = answer {
            std::thread::sleep(delay);
            answer = *inner;
        }
        match answer {
            Answer::Holds(key) => Lookup::Found(Keys::one(key)),
            Answer::Empty => Lookup::NoItem,
            Answer::Locked | Answer::LockedOver(_) => Lookup::Locked,
            Answer::NoCollection => Lookup::NoCollection,
            Answer::NoStore => Lookup::NoStore("no keyring in this test".into()),
            Answer::Failed => Lookup::Failed(Failure::Service("the test keyring fails".into())),
            Answer::Slow(..) => unreachable!("unwound above"),
        }
    }

    fn create(&self, key: &Key) -> Result<(), Failure> {
        let mut state = self.state.lock().unwrap();
        state.answer = Answer::Holds(key.clone());
        state.created += 1;
        Ok(())
    }

    fn unlock(&self) -> Result<(), UnlockError> {
        let takes = {
            let mut state = self.state.lock().unwrap();
            state.unlocks += 1;
            state.unlock_takes
        };
        std::thread::sleep(takes);
        let mut state = self.state.lock().unwrap();
        state.unlock.clone()?;
        match &state.answer {
            Answer::Locked | Answer::NoCollection => state.answer = Answer::Empty,
            Answer::LockedOver(key) => state.answer = Answer::Holds(key.clone()),
            _ => {}
        }
        Ok(())
    }
}
