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
    NoStore,
    Failed,
    /// Answers as the inner answer, but only after this long.
    Slow(Duration, Box<Answer>),
}

struct State {
    answer: Answer,
    created: usize,
    looks: usize,
    unlock: Result<(), UnlockError>,
}

pub struct MemoryKeys {
    state: Mutex<State>,
}

impl MemoryKeys {
    pub fn new(answer: Answer) -> Self {
        Self { state: Mutex::new(State { answer, created: 0, looks: 0, unlock: Ok(()) }) }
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
        let mut state = self.state.lock().unwrap();
        state.unlock.clone()?;
        match &state.answer {
            Answer::Locked => state.answer = Answer::Empty,
            Answer::LockedOver(key) => state.answer = Answer::Holds(key.clone()),
            _ => {}
        }
        Ok(())
    }
}
