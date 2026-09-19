//! The client accepts a reply only for the request still owned by that view.
use crate::wire::*;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Requests {
    pub generation: u64,
    serial: u64,
    pending: BTreeMap<u64, u64>,
}
impl Requests {
    pub fn issue(&mut self, owner: u64) -> u64 {
        self.serial += 1;
        self.pending.retain(|_, value| *value != owner);
        self.pending.insert(self.serial, owner);
        self.serial
    }
    pub fn close(&mut self, owner: u64) {
        self.pending.retain(|_, value| *value != owner);
    }
    pub fn reset(&mut self) {
        self.generation += 1;
        self.pending.clear();
    }
    pub fn accept(&mut self, id: u64, generation: u64) -> Option<u64> {
        if generation != self.generation {
            return None;
        }
        self.pending.remove(&id)
    }
}

#[derive(Default)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub revision: Option<u64>,
    pub next: Option<usize>,
}
impl Listing {
    pub fn apply(&mut self, offset: usize, page: Page) -> Result<(), Fault> {
        if offset != 0 && (self.next != Some(offset) || self.revision != Some(page.revision)) {
            return Err(Fault::Changed);
        }
        if offset == 0 {
            self.entries.clear();
        }
        self.entries.extend(page.entries);
        self.revision = Some(page.revision);
        self.next = page.next;
        Ok(())
    }
}
