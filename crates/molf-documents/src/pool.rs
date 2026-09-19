//! The workers every read, parse and highlight runs on.
//!
//! **Why a pool, and why this size.** The service starts at most one job per
//! document at a time, so a gigabyte log being parsed holds one worker and the
//! documents next to it go to the others. The pool is as wide as the machine
//! has cores (and never narrower than four, so that a small VM still has room
//! around one huge file): parsing is CPU-bound, and more threads than cores
//! would finish nothing sooner. That is a width, not a quota — nothing is
//! refused when every worker is busy, the job waits its turn (A20). A thread
//! per job was the alternative; it makes a burst of events over fifty open
//! diffs into fifty threads each spawning `git`, for no gain.
//!
//! Threads are started when first needed and then kept: an idle worker is a
//! parked thread and costs nothing, and the daemon's idle exit looks at
//! `Documents::has_work`, not at threads.

use std::{
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Condvar, Mutex},
    thread,
};

type Job = Box<dyn FnOnce() + Send>;

const MIN_WORKERS: usize = 4;

pub(crate) struct Pool {
    shared: Arc<Shared>,
}

struct Shared {
    queue: Mutex<Queue>,
    available: Condvar,
    width: usize,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    idle: usize,
    threads: usize,
    shutdown: bool,
}

impl Pool {
    pub fn new() -> Self {
        let width = thread::available_parallelism().map_or(MIN_WORKERS, |cores| cores.get().max(MIN_WORKERS));
        Self { shared: Arc::new(Shared { queue: Mutex::new(Queue::default()), available: Condvar::new(), width }) }
    }

    pub fn submit(&self, job: impl FnOnce() + Send + 'static) {
        let mut queue = self.shared.queue.lock().unwrap();
        if queue.shutdown {
            return;
        }
        queue.jobs.push_back(Box::new(job));
        // More waiting jobs than waiting workers, not "nobody is idle": two
        // jobs submitted before one parked worker wakes up must not end up
        // queued behind each other while the pool has room to grow.
        if queue.jobs.len() > queue.idle && queue.threads < self.shared.width {
            let shared = self.shared.clone();
            let spawned = thread::Builder::new().name("molf-documents".into()).spawn(move || work(&shared));
            // A thread that cannot be started is not fatal while another one
            // exists to take the job; with none at all the job would wait for
            // ever, and that is worth a loud failure.
            match spawned {
                Ok(_) => queue.threads += 1,
                Err(error) => assert!(queue.threads > 0, "no worker thread for documents: {error}"),
            }
        }
        self.shared.available.notify_one();
    }

    pub fn shutdown(&self) {
        let mut queue = self.shared.queue.lock().unwrap();
        queue.shutdown = true;
        queue.jobs.clear();
        self.shared.available.notify_all();
    }
}

fn work(shared: &Shared) {
    let mut queue = shared.queue.lock().unwrap();
    loop {
        if queue.shutdown {
            return;
        }
        match queue.jobs.pop_front() {
            Some(job) => {
                drop(queue);
                // A job reports its own failure; this only keeps a panic in
                // one read from taking a worker away from all the others.
                let _ = catch_unwind(AssertUnwindSafe(job));
                queue = shared.queue.lock().unwrap();
            }
            None => {
                queue.idle += 1;
                queue = shared.available.wait(queue).unwrap();
                queue.idle -= 1;
            }
        }
    }
}
