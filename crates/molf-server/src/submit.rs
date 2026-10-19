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
//! A hidden cursor is no answer by itself (D441). Claude Code 2.1.303 hides
//! it at the start of every repaint and shows it at the end, and the engine
//! is fed one pty read — a few KiB — at a time: a large frame, or one a
//! loaded host wrote in pieces, leaves it hidden between two reads. So the
//! line before the paste is waited for through a repaint, and only a cursor
//! hidden for `HIDDEN_FOR` on end says the message left the line. On a
//! conversation its prompt cache holds, the same Claude Code answers
//! `/model x` and `/effort x` with a dialog in the input box's place, its
//! focus on "Yes, switch to …": the person chose in the chat and sees no
//! dialog there, and the next message would be pasted into it and lost to
//! its Enter — so the daemon presses that Enter and waits for it to close.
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
use molf_session::{InputError, Key, Pos, Session};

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
/// How long the cursor must stay hidden on end for that to mean the input
/// line is gone — a dialog in its place — and not a repaint caught between
/// two pty reads (D441), which is over in a millisecond, tens on a loaded
/// host.
const HIDDEN_FOR: Duration = Duration::from_millis(100);
/// How long a cursor hidden before the paste is waited for, the repaint
/// that hid it to end, before the message goes unwatched (D441).
const SHOWN_WAIT: Duration = Duration::from_millis(150);
/// The titles of the dialog Claude Code 2.1.303 may answer `/model x` and
/// `/effort x` with (`jde`): the conversation is in its prompt cache, and
/// "Your next response will be slower and use more tokens" (D441).
const SWITCH_TITLES: [&str; 2] = ["Switch model?", "Change effort level?"];
/// How far above the input line the switch dialog may begin: it takes the
/// input box's place, whose top edge is over the line.
const DIALOG_ABOVE: u64 = 3;
/// How long the input line must stand as it did before a switch command for
/// the switch to be done without the dialog: the emptied line may be drawn
/// once before the dialog comes.
const PROMPT_SETTLE: Duration = Duration::from_millis(300);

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
    // An agent whose cursor stays hidden past a repaint before anything is
    // typed shows no input line to watch: its message goes as any program's.
    let watched = match job.confirm {
        Some(wait) if typed => shown(session).map(|before| (wait, before)),
        _ => None,
    };
    // Rows of a switch dialog already there before the command: only one
    // that comes after it is its own.
    let dialog = watched.as_ref().filter(|_| switch_command(text)).map(|(_, before)| {
        let from = before.at.row.saturating_sub(DIALOG_ABOVE);
        (from, switch_dialogs(session, from))
    });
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
    let line = watched.as_ref().and_then(|(wait, before)| Some((*wait, before, drawn(session, before, *wait)?)));
    write(job, || session.input_key(&Key::press("enter", 0)).map_err(refusal))?;
    if let Some((wait, before, line)) = line
        && confirm(job, &line, wait)
        && let Some((from, shown)) = dialog
    {
        switch_dialog(job, before, (from, shown), wait);
    }
    Ok(())
}

/// One look at an agent's input line (D440): where the cursor stands, and
/// its row's text up to it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    at: Pos,
    text: String,
}

impl Line {
    /// `None` while the cursor is hidden.
    fn look(session: &Session) -> Option<Line> {
        session.text_before_cursor().map(|(at, text)| Line { at, text })
    }

    /// The same input line: its text and the cursor's column. Not its row —
    /// output above the input box scrolls it, and what is in it stays.
    fn same(&self, other: &Line) -> bool {
        self.text == other.text && self.at.col == other.at.col
    }

    fn blank(&self) -> bool {
        self.text.trim().is_empty()
    }
}

/// The input line before the paste. A cursor hidden by a repaint caught
/// between two pty reads is waited for (D441); still hidden after
/// `SHOWN_WAIT`, the program shows no input line, and nothing is watched.
fn shown(session: &Session) -> Option<Line> {
    let mut line = None;
    wait_until(
        || {
            line = Line::look(session);
            line.is_some() || !session.is_alive()
        },
        SHOWN_WAIT,
    );
    line
}

/// The input line with the message in, once the agent has drawn it there:
/// waited for up to `wait`, for an agent too busy to take the paste in by
/// the end of the settle — the very agent whose Enter would come while it
/// still takes the paste in. Never drawn, the Enter goes in all the same,
/// as a person's would, and nothing is watched after it.
fn drawn(session: &Session, before: &Line, wait: Duration) -> Option<Line> {
    let mut line = None;
    wait_until(
        || {
            line = pasted_line(before, Line::look(session));
            line.is_some()
        },
        wait,
    );
    line
}

/// The line to watch after the Enter: the input line with the message in,
/// if the paste changed it. A line the paste left as it was — the cursor
/// hidden, the paste shown elsewhere — says nothing of where the message
/// is. A blank one counts on another row only (D441): a message that
/// filled the box's last row to its edge, or ended in a line break, leaves
/// the cursor at the start of an empty row under it.
fn pasted_line(before: &Line, after: Option<Line>) -> Option<Line> {
    after.filter(|after| !after.same(before) && (!after.blank() || after.at.row != before.at.row))
}

/// Whether the message is still in the agent's input line, look by look
/// (D441). A hidden cursor is no answer — a repaint caught between two pty
/// reads — until it has stayed hidden for `HIDDEN_FOR`: then the program
/// shows something else than its input, a dialog the message opened.
struct Watch<'a> {
    line: &'a Line,
    hidden_since: Option<Instant>,
}

impl<'a> Watch<'a> {
    fn new(line: &'a Line) -> Self {
        Watch { line, hidden_since: None }
    }

    /// Whether the message has left the line, by the look `now` taken at
    /// `at`.
    fn gone(&mut self, now: Option<&Line>, at: Instant) -> bool {
        match now {
            Some(now) => {
                self.hidden_since = None;
                !now.same(self.line)
            }
            None => at.saturating_duration_since(*self.hidden_since.get_or_insert(at)) >= HIDDEN_FOR,
        }
    }
}

/// Until the agent's input line no longer shows the message (see the
/// module's comment): the next message must not join it. One more Enter
/// if `wait` passes first, and as long again; never a third. A queued
/// message's gate refuses that Enter once the agent left its prompt — a
/// turn begun is the message taken. Whether the message left the line.
fn confirm(job: &Job, line: &Line, wait: Duration) -> bool {
    let session = &job.session;
    let mut watch = Watch::new(line);
    let mut gone = || !session.is_alive() || watch.gone(Line::look(session).as_ref(), Instant::now());
    if wait_until(&mut gone, wait) {
        return true;
    }
    tracing::debug!(wait = ?wait, "submitted message still in the input line; Enter once more");
    if write(job, || session.input_key(&Key::press("enter", 0)).map_err(refusal)).is_err() {
        return false;
    }
    if wait_until(&mut gone, wait) {
        return true;
    }
    tracing::warn!(wait = ?wait, "submitted message still in the input line after a second Enter; going on");
    false
}

/// Whether `text` is `/model x` or `/effort x`: a switch Claude Code may
/// ask to confirm (D441). Without a choice each opens a picker, which is
/// the person's to work.
fn switch_command(text: &str) -> bool {
    let mut words = text.split_whitespace();
    matches!(words.next(), Some("/model" | "/effort")) && words.next().is_some()
}

/// How many switch dialog titles the live rows show from row `from` down.
fn switch_dialogs(session: &Session, from: u64) -> usize {
    let text = live_text(session, from);
    SWITCH_TITLES.iter().map(|title| text.matches(title).count()).sum()
}

/// After a switch command left the input line (see the module's comment):
/// the dialog it may have opened, looked for from `from` down, beyond the
/// `shown` titles there before, until the line stands as it did before the
/// command for `PROMPT_SETTLE` — switched without asking — or `wait`
/// passes. Open, its Enter — "Yes, switch to …", the person's choice — and
/// the wait for it to close, as long again at most; never a second Enter:
/// a dialog that stays is no longer known to be this one.
fn switch_dialog(job: &Job, prompt: &Line, (from, shown): (u64, usize), wait: Duration) {
    let session = &job.session;
    let mut back_since = None;
    let mut open = false;
    wait_until(
        || {
            if !session.is_alive() {
                return true;
            }
            if switch_dialogs(session, from) > shown {
                open = true;
                return true;
            }
            let at = Instant::now();
            match Line::look(session) {
                Some(line) if line.same(prompt) => {
                    at.saturating_duration_since(*back_since.get_or_insert(at)) >= PROMPT_SETTLE
                }
                Some(_) => {
                    back_since = None;
                    false
                }
                // A repaint between two reads: no answer either way.
                None => false,
            }
        },
        wait,
    );
    if !open {
        return;
    }
    tracing::debug!("the switch asks to be confirmed; Enter for the choice made");
    if write(job, || session.input_key(&Key::press("enter", 0)).map_err(refusal)).is_ok()
        && !wait_until(|| !session.is_alive() || switch_dialogs(session, from) <= shown, wait)
    {
        tracing::warn!(wait = ?wait, "the switch dialog still open after its Enter; going on");
    }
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

/// The numbers of the `[Image #N]` on the screen's live rows. A set, not a
/// count: a picture of an earlier message scrolled off as the input grew is
/// no picture taken.
fn pictures_shown(session: &Session) -> BTreeSet<u32> {
    picture_numbers(&live_text(session, 0))
}

/// The text of the screen's live rows from row `from` down — not where a
/// viewer scrolled to: the prompt is at the bottom.
fn live_text(session: &Session, from: u64) -> String {
    let bar = session.scrollbar();
    let cols = session.size().cols;
    let (Some(last), Some(right)) = (bar.total.checked_sub(1), cols.checked_sub(1)) else { return String::new() };
    let first = bar.total.saturating_sub(bar.len).max(from);
    if first > last {
        return String::new();
    }
    session.read_text((first, 0), (last, right)).unwrap_or_default()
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

    fn line(row: u64, text: &str) -> Line {
        Line { at: Pos { row, col: text.chars().count() as u16 + 1 }, text: text.into() }
    }

    /// D440: only a line the paste changed is watched, and the message is
    /// in it while the line reads the same.
    #[test]
    fn the_line_watched_is_the_one_the_paste_made() {
        let prompt = line(20, "❯");
        assert_eq!(pasted_line(&prompt, Some(line(20, "❯ hello there"))), Some(line(20, "❯ hello there")));
        let draft = line(20, "❯ draft");
        assert_eq!(pasted_line(&draft, Some(line(20, "❯ draft and more"))), Some(line(20, "❯ draft and more")));
        assert_eq!(pasted_line(&line(20, "> hi"), Some(line(20, "> hi"))), None, "not drawn yet, or never");
        assert_eq!(pasted_line(&line(21, "> hi"), Some(line(22, "> hi"))), None, "scrolled, not drawn");
        assert_eq!(pasted_line(&line(20, ">"), None), None, "the cursor hidden");
        assert_eq!(pasted_line(&line(20, "❯"), Some(line(20, "  "))), None, "blank on the same row");
    }

    /// D441: a message that filled the box's last row to its edge, or ended
    /// in a line break, leaves the cursor at the start of an empty row under
    /// it — drawn all the same.
    #[test]
    fn a_blank_row_under_the_prompt_is_the_paste_drawn() {
        let prompt = Line { at: Pos { row: 20, col: 2 }, text: "❯".into() };
        let under = Line { at: Pos { row: 21, col: 2 }, text: String::new() };
        assert_eq!(pasted_line(&prompt, Some(under.clone())), Some(under.clone()));
        let mut watch = Watch::new(&under);
        let at = Instant::now();
        assert!(!watch.gone(Some(&Line { at: Pos { row: 22, col: 2 }, text: String::new() }), at), "scrolled");
        assert!(watch.gone(Some(&Line { at: Pos { row: 23, col: 0 }, text: String::new() }), at), "a dialog");
        assert!(watch.gone(Some(&prompt), at), "sent");
    }

    /// D441: the message is in the line while the line reads the same,
    /// whatever a repaint between two pty reads hid for a moment; it left
    /// when the line changed, or the cursor stayed hidden.
    #[test]
    fn a_hidden_cursor_is_no_answer_until_it_stays_hidden() {
        let sent = line(20, "❯ hello there");
        let at = Instant::now();
        let mut watch = Watch::new(&sent);
        assert!(!watch.gone(Some(&sent), at));
        assert!(!watch.gone(None, at), "a repaint caught between two reads");
        assert!(!watch.gone(None, at + HIDDEN_FOR / 2));
        assert!(!watch.gone(Some(&sent), at + HIDDEN_FOR), "shown again, the message still in");
        assert!(!watch.gone(None, at + HIDDEN_FOR * 3 / 2), "hidden afresh: its own stretch");
        assert!(watch.gone(None, at + HIDDEN_FOR * 5 / 2), "hidden on end: a dialog");

        let mut watch = Watch::new(&sent);
        assert!(watch.gone(Some(&line(20, "❯")), at), "sent: the line is empty again");
        assert!(watch.gone(Some(&line(20, "❯ hello thereand more")), at), "another paste: no longer this line");
        assert!(!watch.gone(Some(&line(25, "❯ hello there")), at), "scrolled by output above");
    }

    #[test]
    fn only_a_switch_with_a_choice_may_ask_to_be_confirmed() {
        assert!(switch_command("/model opus"));
        assert!(switch_command("/effort high"));
        assert!(!switch_command("/model"), "a picker: the person's");
        assert!(!switch_command("/modelx opus"));
        assert!(!switch_command("hello /model opus"));
        assert!(!switch_command("/compact"));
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
