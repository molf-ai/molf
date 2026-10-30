//! A keyring in memory, for tests here and in the daemon: every answer a
//! real one can give, on demand.

use std::sync::Mutex;
use std::time::Duration;

use super::{Key, KeyStore, Lookup};

/// What [`MemoryKeys`] answers to a lookup.
#[derive(Debug, Clone)]
pub enum Answer {
    Holds(Key),
    Empty,
    Locked,
    NoStore,
    Failed,
    /// An item under our name that is not a key.
    Garbage,
    /// Answers "locked", but only after this long.
    Silent(Duration),
}

pub struct MemoryKeys {
    state: Mutex<(Answer, usize)>,
}

impl MemoryKeys {
    pub fn new(answer: Answer) -> Self {
        Self { state: Mutex::new((answer, 0)) }
    }

    pub fn holding(key: Key) -> Self {
        Self::new(Answer::Holds(key))
    }

    /// Change what it answers from now on: lock it, empty it.
    pub fn answer(&self, answer: Answer) {
        self.state.lock().unwrap().0 = answer;
    }

    /// How many keys were created in it.
    pub fn created(&self) -> usize {
        self.state.lock().unwrap().1
    }

    pub fn key(&self) -> Option<Key> {
        match &self.state.lock().unwrap().0 {
            Answer::Holds(key) => Some(key.clone()),
            _ => None,
        }
    }
}

impl KeyStore for MemoryKeys {
    fn lookup(&self) -> Lookup {
        let answer = self.state.lock().unwrap().0.clone();
        match answer {
            Answer::Holds(key) => Lookup::Found(key),
            Answer::Empty => Lookup::NoItem,
            Answer::Locked => Lookup::Locked,
            Answer::NoStore => Lookup::NoStore("no keyring in this test".into()),
            Answer::Failed => Lookup::Failed("the test keyring fails".into()),
            Answer::Garbage => Lookup::Failed("the item is not a key".into()),
            Answer::Silent(delay) => {
                std::thread::sleep(delay);
                Lookup::Locked
            }
        }
    }

    fn create(&self, key: &Key) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        state.0 = Answer::Holds(key.clone());
        state.1 += 1;
        Ok(())
    }

    fn unlock(&self) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        if matches!(state.0, Answer::Locked) {
            state.0 = Answer::Empty;
        }
        Ok(())
    }
}
