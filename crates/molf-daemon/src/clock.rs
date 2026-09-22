//! Things that must happen later: a reported directory settling (P32), the
//! "elsewhere" mark lighting up, the idle-exit check (DM4).
//!
//! One thread that sleeps until the nearest deadline and not a moment less
//! often. With nothing scheduled it sleeps on the channel, so an idle daemon
//! has no timer of its own ticking (A8).

use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    sync::mpsc::{RecvTimeoutError, Sender, channel},
    time::{Duration, Instant},
};

type Job = Box<dyn FnOnce() + Send>;

struct Due {
    at: Instant,
    seq: u64,
    job: Job,
}

impl PartialEq for Due {
    fn eq(&self, other: &Self) -> bool {
        self.at == other.at && self.seq == other.seq
    }
}
impl Eq for Due {}
impl PartialOrd for Due {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Due {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.at, self.seq).cmp(&(other.at, other.seq))
    }
}

#[derive(Clone)]
pub struct Clock {
    sender: Sender<(Instant, Job)>,
}

impl Clock {
    pub fn start() -> Self {
        let (sender, receiver) = channel::<(Instant, Job)>();
        std::thread::Builder::new()
            .name("clock".into())
            .spawn(move || {
                let mut heap: BinaryHeap<Reverse<Due>> = BinaryHeap::new();
                let mut seq = 0u64;
                loop {
                    let wait = heap.peek().map(|due| due.0.at.saturating_duration_since(Instant::now()));
                    let received = match wait {
                        Some(wait) => receiver.recv_timeout(wait),
                        None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    };
                    match received {
                        Ok((at, job)) => {
                            seq += 1;
                            heap.push(Reverse(Due { at, seq, job }));
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                    while heap.peek().is_some_and(|due| due.0.at <= Instant::now()) {
                        let Reverse(due) = heap.pop().expect("peeked");
                        (due.job)();
                    }
                }
            })
            .expect("clock thread");
        Self { sender }
    }

    pub fn after(&self, delay: Duration, job: impl FnOnce() + Send + 'static) {
        let _ = self.sender.send((Instant::now() + delay, Box::new(job)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn jobs_run_in_deadline_order_not_in_submission_order() {
        let clock = Clock::start();
        let seen = Arc::new(Mutex::new(Vec::new()));
        for (delay, tag) in [(60, "late"), (10, "early"), (30, "middle")] {
            let seen = seen.clone();
            clock.after(Duration::from_millis(delay), move || seen.lock().unwrap().push(tag));
        }
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(*seen.lock().unwrap(), vec!["early", "middle", "late"]);
    }
}
