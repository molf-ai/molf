//! Submitted messages (D291): a message typed outside the terminal — the
//! field under it, the chat, a phone — goes into the program as one whole:
//! its text as a paste, and then Enter, pressed here.
//!
//! The Enter is the daemon's and not the client's because of where the
//! client may be: two keystroke messages from a window a network away can
//! arrive split by the latency, and an agent's TUI does not take an Enter
//! that comes while it is still taking a paste in as a plain Enter (below).
//! Here the paste is known to be in the program's input before the clock
//! for the Enter starts, whatever the link.
//!
//! One queue per session, worked by one thread while it has messages, in
//! the order they reached the daemon: a second message must neither paste
//! between the first one's text and its Enter, nor overtake it — nor go in
//! before the first has left the program's input line (D440). Claude Code
//! 2.1.303 holds an Enter that comes while it still takes a paste in and
//! presses it itself once the paste is in, a render later; a paste that
//! arrives before that is added to the same input, and the held Enter sends
//! both as one message — `hello/model opus`. A busy host or the end of a
//! long turn is all it takes for the paste to be taken in later than the
//! Enter comes. So, for an agent, the text before the cursor is watched:
//! the Enter waits until the paste is drawn there — taken in — and after
//! the Enter the queue waits until the line is no longer what the paste
//! made it. Still there after `Timing::submit_confirm`, the Enter is
//! pressed once more — a program that dropped the first — and the queue
//! goes on after as long again whatever the line shows. A shell is not
//! watched: it is no agent, and its Enter is no message to lose.
//!
//! A message with files (D365) is pasted in pieces: its text up to a file,
//! the file's path alone, the text on to the next. Claude Code 2.1.302
//! makes a picture — its `[Image #N]` at the cursor — of a paste that is
//! nothing but a picture's path; a path inside a longer paste stays text,
//! and the paste's other lines are moved after the pictures and joined
//! with line breaks. It reads the picture after the paste, and an Enter
//! that arrives meanwhile is dropped, not kept: so after each path the
//! daemon waits until a `[Image #N]` it had not shown before is on the
//! screen, or `submit_picture` has passed.

use std::{
    collections::{BTreeSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use molf_proto::{Attachment, CallError, CallResult, ErrorCode, RefusedReason};
use molf_session::{InputError, Key, Session};

/// How long the paste may take to reach the pty before the Enter goes in
/// anyway: a program that stopped reading gets it queued behind the text,
/// in order, as a person's Enter would be.
const DRAIN_WAIT: Duration = Duration::from_secs(5);
/// How often the screen is looked at for a picture's `[Image #N]`.
const PICTURE_POLL: Duration = Duration::from_millis(20);
/// After the `[Image #N]` is drawn: the frame is the program's state
/// already, and a moment more lets its paste handling end.
const PICTURE_SETTLE: Duration = Duration::from_millis(50);
/// How often an agent's input line is looked at around the Enter (D440):
/// the cursor and the text of one row, under the engine lock.
const CONFIRM_POLL: Duration = Duration::from_millis(10);

/// One message on its way, and who hears how it went.
pub struct Job {
    pub session: Arc<Session>,
    pub text: String,
    /// Files pasted where they stand in `text`, in order (`check`).
    pub attachments: Vec<Attachment>,
    pub settle: Duration,
    /// How long a pasted path may take to become a picture (D365).
    pub picture_wait: Duration,
    /// Holds the hook state stable for each write, but never during settling.
    pub gate: Option<Gate>,
    /// An agent runs in the session: how long it may take to draw the
    /// message in its input line, and the line may show it after the Enter
    /// (`Timing::submit_confirm`, D440). `None` for a program that is no
    /// agent: nothing is watched.
    pub confirm: Option<Duration>,
    pub answer: Box<dyn FnOnce(CallResult) + Send>,
}

pub type Gate = Box<dyn Fn(&mut dyn FnMut() -> Result<(), CallError>) -> Result<(), CallError> + Send>;

/// Whether `attachments` can be pasted into `text`: each in it, on a
/// character's edge, none before the one ahead of it, none without a path.
pub fn check(text: &str, attachments: &[Attachment]) -> Result<(), CallError> {
    let mut last = 0;
    for attachment in attachments {
        let at = attachment.at as usize;
        if at < last || at > text.len() || !text.is_char_boundary(at) || attachment.path.is_empty() {
            return Err(CallError::failed(format!("no place for an attachment at {at}")));
        }
        last = at;
    }
    Ok(())
}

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

/// The pastes — text, and each file where it stands — their way into the
/// pty, the pause, the Enter. Every write rechecks a queued message's gate.
fn deliver(job: &Job) -> Result<(), CallError> {
    let Job { session, text, attachments, settle, picture_wait, .. } = job;
    let typed = !text.is_empty() || !attachments.is_empty();
    // An agent whose cursor is hidden before anything is typed shows no
    // input line to watch: its message goes as any program's.
    let watched = job.confirm.filter(|_| typed).and_then(|wait| Some((wait, session.text_before_cursor()?)));
    let mut from = 0;
    for attachment in attachments {
        let at = attachment.at as usize;
        paste(job, &text.as_bytes()[from..at])?;
        picture(job, attachment, *picture_wait)?;
        from = at;
    }
    paste(job, &text.as_bytes()[from..])?;
    if typed {
        std::thread::sleep(*settle);
    }
    let line = watched.as_ref().and_then(|(wait, before)| Some((*wait, drawn(session, before, *wait)?)));
    write(job, || session.input_key(&Key::press("enter", 0)).map_err(refusal))?;
    if let Some((wait, line)) = line {
        confirm(job, &line, wait);
    }
    Ok(())
}

/// The input line with the message in, once the agent has drawn it there:
/// waited for up to `wait`, for an agent too busy to take the paste in by
/// the end of the settle — the very agent whose Enter would come while it
/// still takes the paste in. Never drawn, the Enter goes in all the same,
/// as a person's would, and nothing is watched after it.
fn drawn(session: &Session, before: &str, wait: Duration) -> Option<String> {
    let mut line = None;
    wait_until(
        || {
            line = pasted_line(before, session.text_before_cursor());
            line.is_some()
        },
        wait,
    );
    line
}

/// The line to watch after the Enter: the text before the cursor with the
/// message in, if the paste changed it. A line the paste left as it was —
/// the cursor hidden, the paste shown elsewhere — says nothing of where the
/// message is, and nothing is watched.
fn pasted_line(before: &str, after: Option<String>) -> Option<String> {
    after.filter(|after| !after.trim().is_empty() && after != before)
}

/// Whether the input line still reads as it did with the message in: the
/// program has not taken it yet. A hidden cursor is a program showing
/// something else than its input — a dialog the message opened.
fn still_in(line: &str, now: Option<&str>) -> bool {
    now == Some(line)
}

/// Until the agent's input line no longer shows the message (see the
/// module's comment): the next message must not join it. One more Enter
/// if `wait` passes first, and as long again; never a third. A queued
/// message's gate refuses that Enter once the agent left its prompt — a
/// turn begun is the message taken.
fn confirm(job: &Job, line: &str, wait: Duration) {
    let session = &job.session;
    let gone = || !session.is_alive() || !still_in(line, session.text_before_cursor().as_deref());
    if wait_until(gone, wait) {
        return;
    }
    tracing::debug!(wait = ?wait, "submitted message still in the input line; Enter once more");
    if write(job, || session.input_key(&Key::press("enter", 0)).map_err(refusal)).is_err() || wait_until(gone, wait) {
        return;
    }
    tracing::warn!(wait = ?wait, "submitted message still in the input line after a second Enter; going on");
}

/// Whether `done` came true within `wait`, looked at every `CONFIRM_POLL`.
fn wait_until(mut done: impl FnMut() -> bool, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(CONFIRM_POLL);
    }
}

fn write(job: &Job, mut action: impl FnMut() -> Result<(), CallError>) -> Result<(), CallError> {
    match &job.gate {
        Some(gate) => gate(&mut action),
        None => action(),
    }
}

/// One paste, in the pty's input before this returns.
fn paste(job: &Job, bytes: &[u8]) -> Result<(), CallError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let session = &job.session;
    write(job, || session.paste(bytes).map_err(refusal))?;
    let deadline = Instant::now() + DRAIN_WAIT;
    while session.queued_input_bytes() > 0 && session.is_alive() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// A file's path, pasted alone, and the wait for the program to make a
/// picture of it: a `[Image #N]` on the screen that was not there before.
/// A program that never does — not Claude Code, a file it could not read —
/// has the path as text, and the message goes on after `wait`.
fn picture(job: &Job, attachment: &Attachment, wait: Duration) -> Result<(), CallError> {
    let session = &job.session;
    let before = pictures_shown(session);
    paste(job, &path_bytes(attachment.path.as_path()))?;
    let deadline = Instant::now() + wait;
    while session.is_alive() && Instant::now() < deadline {
        if pictures_shown(session).difference(&before).next().is_some() {
            std::thread::sleep(PICTURE_SETTLE);
            return Ok(());
        }
        std::thread::sleep(PICTURE_POLL);
    }
    tracing::debug!(path = %attachment.path.display(), "no new [Image #N] on the screen; going on");
    Ok(())
}

/// The path as the program's own system spells it: its bytes on Unix.
#[cfg(unix)]
fn path_bytes(path: &std::path::Path) -> Vec<u8> {
    std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()).to_vec()
}

#[cfg(not(unix))]
fn path_bytes(path: &std::path::Path) -> Vec<u8> {
    path.to_string_lossy().into_owned().into_bytes()
}

/// The numbers of the `[Image #N]` on the screen's live rows — not where a
/// viewer scrolled to: the prompt is at the bottom. A set, not a count: a
/// picture of an earlier message scrolled off as the input grew is no
/// picture taken.
fn pictures_shown(session: &Session) -> BTreeSet<u32> {
    let bar = session.scrollbar();
    let cols = session.size().cols;
    let (Some(last), Some(right)) = (bar.total.checked_sub(1), cols.checked_sub(1)) else { return BTreeSet::new() };
    let first = bar.total.saturating_sub(bar.len);
    session.read_text((first, 0), (last, right)).map(|text| picture_numbers(&text)).unwrap_or_default()
}

/// Every `N` of `[Image #N]` in `text`, as Claude Code writes them.
fn picture_numbers(text: &str) -> BTreeSet<u32> {
    const MARK: &str = "[Image #";
    let mut found = BTreeSet::new();
    let mut rest = text;
    while let Some(start) = rest.find(MARK) {
        rest = &rest[start + MARK.len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && rest[digits..].starts_with(']')
            && let Ok(number) = rest[..digits].parse()
        {
            found.insert(number);
        }
    }
    found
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
    fn the_pictures_on_a_screen_are_their_numbers() {
        let screen = "> look at [Image #3] and [Image #12]\n  [Image #] [Image #x] [Pasted text #1]";
        assert_eq!(picture_numbers(screen).into_iter().collect::<Vec<_>>(), [3, 12]);
        assert!(picture_numbers("").is_empty());
    }

    #[test]
    fn an_attachment_must_stand_in_its_text() {
        let at = |at| Attachment { at, path: molf_proto::WirePath::from("/r/1.png") };
        assert!(check("see it", &[at(0), at(4), at(6)]).is_ok());
        assert!(check("", &[at(0)]).is_ok(), "a picture alone");
        assert!(check("see", &[at(4)]).is_err(), "past the end");
        assert!(check("see", &[at(2), at(1)]).is_err(), "out of order");
        assert!(check("ёж", &[at(1)]).is_err(), "inside a character");
        let nowhere = Attachment { at: 0, path: molf_proto::WirePath::default() };
        assert!(check("x", &[nowhere]).is_err(), "no path");
    }

    /// D440: only a line the paste changed is watched, and the message is
    /// in it while the line reads the same.
    #[test]
    fn the_line_watched_is_the_one_the_paste_made() {
        let line = pasted_line("❯", Some("❯ hello there".into()));
        assert_eq!(line.as_deref(), Some("❯ hello there"));
        assert_eq!(pasted_line("❯ draft", Some("❯ draft and more".into())).as_deref(), Some("❯ draft and more"));
        assert_eq!(pasted_line("> hi", Some("> hi".into())), None, "not drawn yet, or never");
        assert_eq!(pasted_line(">", None), None, "the cursor hidden");
        assert_eq!(pasted_line("", Some("  ".into())), None, "blank");

        assert!(still_in("❯ hello there", Some("❯ hello there")));
        assert!(!still_in("❯ hello there", Some("❯")), "sent: the line is empty again");
        assert!(!still_in("❯ hello there", None), "a dialog hid the cursor");
        assert!(!still_in("> one", Some("> onetwo")), "another paste: no longer this line");
    }

    #[test]
    fn a_wait_ends_when_its_condition_comes_true_or_its_time_is_up() {
        let started = Instant::now();
        assert!(wait_until(|| true, Duration::from_secs(5)));
        assert!(started.elapsed() < Duration::from_secs(1));
        let calls = std::cell::Cell::new(0);
        assert!(wait_until(
            || {
                calls.set(calls.get() + 1);
                calls.get() == 3
            },
            Duration::from_secs(5)
        ));
        assert_eq!(calls.get(), 3);
        let started = Instant::now();
        assert!(!wait_until(|| false, Duration::from_millis(50)));
        assert!(started.elapsed() >= Duration::from_millis(50));
    }

    #[test]
    fn a_long_text_settles_longer_but_not_for_ever() {
        let base = Duration::from_millis(200);
        assert_eq!(settle(base, 0), base);
        assert_eq!(settle(base, 640), Duration::from_millis(210));
        assert_eq!(settle(base, 10_000_000), base * 5);
    }
}
