//! Submitted messages (D291): a message typed outside the terminal — the
//! field under it, the chat, a phone — goes into the program as one whole:
//! its text as a paste, and then Enter, pressed here.
//!
//! The Enter is the daemon's and not the client's because of where the
//! client may be: two keystroke messages from a window a network away can
//! arrive split by the latency, and Claude Code takes an Enter that comes
//! while it is still taking a paste in for a line break of the message.
//! Here the paste is known to be in the program's input before the clock
//! for the Enter starts, whatever the link.
//!
//! One queue per session, worked by one thread while it has messages, in
//! the order they reached the daemon: a second message must neither paste
//! between the first one's text and its Enter, nor overtake it.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use molf_proto::{CallError, CallResult, ErrorCode, RefusedReason};
use molf_session::{InputError, Key, Session};

/// How long the paste may take to reach the pty before the Enter goes in
/// anyway: a program that stopped reading gets it queued behind the text,
/// in order, as a person's Enter would be.
const DRAIN_WAIT: Duration = Duration::from_secs(5);

/// One message on its way, and who hears how it went.
pub struct Job {
    pub session: Arc<Session>,
    pub text: String,
    pub settle: Duration,
    /// Holds the hook state stable for each write, but never during settling.
    pub gate: Option<Gate>,
    pub answer: Box<dyn FnOnce(CallResult) + Send>,
}

pub type Gate = Box<dyn Fn(&mut dyn FnMut() -> Result<(), CallError>) -> Result<(), CallError> + Send>;

/// A session's messages waiting for their turn.
#[derive(Default)]
pub struct Submits {
    jobs: VecDeque<Job>,
    /// A thread is working the queue: it takes what is added meanwhile.
    busy: bool,
}

/// Queues `job` behind the session's other messages, and starts the thread
/// that delivers them if none is running.
pub fn queue(submits: &Arc<Mutex<Submits>>, job: Job) {
    {
        let mut queue = submits.lock().unwrap();
        queue.jobs.push_back(job);
        if queue.busy {
            return;
        }
        queue.busy = true;
    }
    let worker = submits.clone();
    if let Err(error) = std::thread::Builder::new().name("submit".into()).spawn(move || work(&worker)) {
        // Nobody will deliver them: each is answered with why, and the
        // next message tries again.
        tracing::warn!("submit thread not started: {error}");
        let jobs = {
            let mut queue = submits.lock().unwrap();
            queue.busy = false;
            std::mem::take(&mut queue.jobs)
        };
        for job in jobs {
            (job.answer)(CallResult::Error(CallError::new(ErrorCode::Failed).with_message(error.to_string())));
        }
    }
}

fn work(submits: &Mutex<Submits>) {
    loop {
        let job = {
            let mut queue = submits.lock().unwrap();
            match queue.jobs.pop_front() {
                Some(job) => job,
                None => {
                    queue.busy = false;
                    return;
                }
            }
        };
        let result = match deliver(&job) {
            Ok(()) => CallResult::Ok,
            Err(error) => CallResult::Error(error),
        };
        (job.answer)(result);
    }
}

/// The paste, its way into the pty, the pause, the Enter.
fn deliver(job: &Job) -> Result<(), CallError> {
    let (session, text, settle) = (&job.session, &job.text, job.settle);
    let write = |mut action: Box<dyn FnMut() -> Result<(), CallError> + '_>| match &job.gate {
        Some(gate) => gate(&mut action),
        None => action(),
    };
    if !text.is_empty() {
        write(Box::new(|| session.paste(text.as_bytes()).map_err(refusal)))?;
        let deadline = Instant::now() + DRAIN_WAIT;
        while session.queued_input_bytes() > 0 && session.is_alive() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(settle);
    }
    write(Box::new(|| session.input_key(&Key::press("enter", 0)).map_err(refusal)))
}

/// The pause before the Enter: the base, and a little more for a long text,
/// which a TUI takes longer to take in — at most five times the base.
pub fn settle(base: Duration, len: usize) -> Duration {
    base + Duration::from_millis((len / 64) as u64).min(base * 4)
}

fn refusal(error: InputError) -> CallError {
    match error {
        InputError::QueueFull => CallError::refused(RefusedReason::QueueFull),
        InputError::TooLarge => CallError::new(ErrorCode::TooLarge),
        InputError::Exited => CallError::refused(RefusedReason::Ended),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_settles_longer_but_not_for_ever() {
        let base = Duration::from_millis(200);
        assert_eq!(settle(base, 0), base);
        assert_eq!(settle(base, 640), Duration::from_millis(210));
        assert_eq!(settle(base, 10_000_000), base * 5);
    }
}
