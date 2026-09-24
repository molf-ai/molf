//! A wake-up that is not lost: raised while nobody waits, it is found by the
//! next wait. What the pump and the compressor sleep on.

use std::{
    sync::{Condvar, Mutex},
    time::Instant,
};

#[derive(Default)]
pub struct Signal {
    raised: Mutex<bool>,
    wake: Condvar,
}

impl Signal {
    pub fn raise(&self) {
        // Every chunk of output lands here; a sleeper already woken needs no
        // second call.
        let mut raised = self.raised.lock().unwrap();
        if !*raised {
            *raised = true;
            self.wake.notify_one();
        }
    }

    /// Blocks until raised, or until `due`.
    pub fn wait(&self, due: Option<Instant>) {
        let mut raised = self.raised.lock().unwrap();
        while !*raised {
            match due {
                None => raised = self.wake.wait(raised).unwrap(),
                Some(due) => {
                    let Some(left) = due.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else {
                        break;
                    };
                    raised = self.wake.wait_timeout(raised, left).unwrap().0;
                }
            }
        }
        *raised = false;
    }
}
