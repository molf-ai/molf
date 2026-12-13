//! Things that must happen later: a reported folder settling, a held
//! notice going out, a holder's note, the idle-exit check.
//!
//! One thread that sleeps until the nearest deadline and not a moment less
//! often. With nothing scheduled it sleeps on the channel, so an idle daemon
//! has no timer of its own ticking.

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

    #[test]
    fn jobs_run_in_deadline_order_not_in_submission_order() {
        let clock = Clock::start();
        let (ran, seen) = channel();
        for (delay, tag) in [(60, "late"), (10, "early"), (30, "middle")] {
            let ran = ran.clone();
            clock.after(Duration::from_millis(delay), move || {
                let _ = ran.send(tag);
            });
        }
        let seen: Vec<_> = (0..3).map_while(|_| seen.recv_timeout(Duration::from_secs(10)).ok()).collect();
        assert_eq!(seen, vec!["early", "middle", "late"]);
    }
}
