//! The thread that keeps the accounts current (D295): it looks at the
//! directories, asks each account's usage every few minutes while a window
//! or a paired phone is there to show it (D340), backs off from an account
//! whose answer fails, and hands the hub what it found.
//!
//! Nobody watching, nothing is asked: the usage endpoint is a service of
//! someone else's, and a daemon on a server runs for weeks with no window.
//! A phone watches only while the app is in front and for the grace after
//! (MB7), so it adds a few looks, not a standing poll. The arrival of
//! either wakes the thread, so the first picture comes at once.
//!
//! `MOLF_USAGE_URL` points the asks at another endpoint — a stand-in
//! service of a test or a demo — and is taken only when it is on this
//! machine (`usage::url`): the token goes nowhere a stray variable says.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use molf_proto::{ClaudeAccount, Usage, UsageProblem, UsageReport, WirePath};

use super::{Credentials, Found};
use crate::{contain::contain, hub::Hub};

/// How often an account's usage is asked while somebody shows it.
pub const INTERVAL: Duration = Duration::from_secs(180);

/// The longest an account that keeps failing waits between two asks.
const LONGEST: Duration = Duration::from_secs(30 * 60);

/// What an asked-for refresh (the window's menu opening) waits for since
/// the last ask: a menu opened and closed ten times is one request.
const SOONEST: Duration = Duration::from_secs(30);

/// How often the directories are looked at again with nobody watching —
/// and how soon the thread notices a hub that is gone.
const IDLE_LOOK: Duration = Duration::from_secs(60);

/// What is known of one account between two looks.
#[derive(Default)]
struct Book {
    report: Option<UsageReport>,
    problem: Option<UsageProblem>,
    asked: Option<Instant>,
    /// Failures in a row: each doubles the wait, up to [`LONGEST`].
    failures: u32,
}

impl Book {
    fn next(&self) -> Option<Instant> {
        let wait = INTERVAL.saturating_mul(1 << self.failures.min(4)).min(LONGEST);
        self.asked.map(|asked| asked + wait)
    }

    /// The service said "too many": a refresh asked for does not ask again.
    fn throttled(&self) -> bool {
        matches!(self.problem, Some(UsageProblem::Refused { status: 429 }))
    }
}

/// The accounts' usage between looks: what the thread keeps.
#[derive(Default)]
pub struct Poller {
    books: HashMap<PathBuf, Book>,
}

impl Poller {
    /// One look: asks what is due through `fetch` (a token in, an answer
    /// out) and says what the accounts are now and when the next ask is.
    /// `watched`: a window or a phone is there to show it. `forced`: one
    /// asked for it.
    pub fn look(
        &mut self,
        found: &[Found],
        watched: bool,
        forced: bool,
        now: Instant,
        mut fetch: impl FnMut(&str) -> Result<UsageReport, UsageProblem>,
    ) -> (Vec<ClaudeAccount>, Option<Instant>) {
        self.books.retain(|dir, _| found.iter().any(|f| &f.dir == dir));
        let mut due: Option<Instant> = None;
        let mut list = Vec::with_capacity(found.len());
        for account in found {
            let book = self.books.entry(account.dir.clone()).or_default();
            match &account.credentials {
                Credentials::None => book.problem = Some(UsageProblem::NoCredentials),
                Credentials::Expired => book.problem = Some(UsageProblem::Expired),
                Credentials::Token(token) => {
                    // A token there now, or renewed since: what was wrong
                    // with the last one no longer is.
                    if matches!(book.problem, Some(UsageProblem::NoCredentials | UsageProblem::Expired)) {
                        book.problem = None;
                    }
                    let is_due = book.next().is_none_or(|next| next <= now);
                    let soonest = book.asked.is_none_or(|asked| now.saturating_duration_since(asked) >= SOONEST);
                    if watched && (is_due || (forced && soonest && !book.throttled())) {
                        book.asked = Some(now);
                        match fetch(token) {
                            Ok(report) => {
                                book.report = Some(report);
                                book.problem = None;
                                book.failures = 0;
                            }
                            Err(problem) => {
                                tracing::info!(account = %account.dir.display(), ?problem, "usage not read");
                                book.problem = Some(problem);
                                book.failures = book.failures.saturating_add(1);
                            }
                        }
                    }
                    if watched && let Some(next) = book.next() {
                        due = Some(due.map_or(next, |due| due.min(next)));
                    }
                }
            }
            list.push(ClaudeAccount {
                dir: WirePath::new(account.dir.clone()),
                email: account.email.clone(),
                default: account.default,
                usage: Usage { report: book.report.clone(), problem: book.problem.clone() },
            });
        }
        (list, due)
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The thread: looks, publishes, sleeps until the next ask or a wake-up.
/// Holds the hub only while it looks.
pub fn run(hub: Weak<Hub>, wake: Arc<crate::signal::Signal>, url: String) {
    let mut poller = Poller::default();
    loop {
        let due = {
            let Some(hub) = hub.upgrade() else { return };
            let accounts = hub.accounts();
            let forced = accounts.take_forced();
            // The accounts' files and the service's answers are other
            // programs' writing: a shape not foreseen ends that read, not
            // the daemon (D343). Files that could not be read leave the
            // accounts as last said, until the next look.
            let found = match accounts.home.as_deref() {
                Some(home) => contain("accounts", || super::discover(home, now_secs().saturating_mul(1000))),
                None => Some(Vec::new()),
            };
            found.map(|found| {
                let (list, due) = poller.look(&found, hub.has_viewers(), forced, Instant::now(), |token| {
                    contain("usage", || super::usage::fetch(&url, token, now_secs())).unwrap_or_else(|| {
                        Err(UsageProblem::Unreachable { detail: "the answer could not be read".into() })
                    })
                });
                let active =
                    super::active(&found, accounts.choice.read().as_deref()).map(|f| (f.dir.clone(), f.default));
                hub.publish_accounts(list, active);
                due
            })
        }
        .flatten();
        wake.wait(Some(due.unwrap_or_else(|| Instant::now() + IDLE_LOOK).min(Instant::now() + IDLE_LOOK)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(dir: &str, credentials: Credentials) -> Found {
        Found { dir: dir.into(), default: false, email: None, credentials }
    }

    fn report(at: u64) -> UsageReport {
        UsageReport { at, five_hour: None, seven_day: None, scoped: Vec::new() }
    }

    #[test]
    fn nothing_is_asked_while_nobody_watches_and_without_a_token() {
        let mut poller = Poller::default();
        let found = [account("/a", Credentials::Token("t".into())), account("/b", Credentials::None)];
        let (list, due) = poller.look(&found, false, true, Instant::now(), |_| panic!("asked with nobody watching"));
        assert_eq!(due, None);
        assert_eq!(list[0].usage, Usage::default());
        assert_eq!(list[1].usage.problem, Some(UsageProblem::NoCredentials));
        let found = [account("/b", Credentials::Expired)];
        let (list, _) = poller.look(&found, true, true, Instant::now(), |_| panic!("asked with an expired token"));
        assert_eq!(list[0].usage.problem, Some(UsageProblem::Expired));
    }

    #[test]
    fn an_account_is_asked_every_interval_and_less_often_while_it_fails() {
        let mut poller = Poller::default();
        let found = [account("/a", Credentials::Token("t".into()))];
        let start = Instant::now();
        let mut asked = 0;
        let (list, due) = poller.look(&found, true, false, start, |_| {
            asked += 1;
            Ok(report(1))
        });
        assert_eq!((asked, due), (1, Some(start + INTERVAL)));
        assert_eq!(list[0].usage.report, Some(report(1)));

        // Not due yet: nothing asked, the answer kept.
        let (list, _) = poller.look(&found, true, false, start + INTERVAL / 2, |_| panic!("asked early"));
        assert_eq!(list[0].usage.report, Some(report(1)));

        // Due, and failing: the old answer stays beside the problem, and
        // the wait doubles.
        let at = start + INTERVAL;
        let (list, due) = poller.look(&found, true, false, at, |_| Err(UsageProblem::Refused { status: 500 }));
        assert_eq!(list[0].usage.report, Some(report(1)));
        assert_eq!(list[0].usage.problem, Some(UsageProblem::Refused { status: 500 }));
        assert_eq!(due, Some(at + INTERVAL * 2));
        let at = at + INTERVAL * 2;
        let (_, due) = poller.look(&found, true, false, at, |_| Err(UsageProblem::Refused { status: 500 }));
        assert_eq!(due, Some(at + INTERVAL * 4));
        // An answer again: back to the interval.
        let at = at + INTERVAL * 4;
        let (list, due) = poller.look(&found, true, false, at, |_| Ok(report(2)));
        assert_eq!((list[0].usage.problem.clone(), due), (None, Some(at + INTERVAL)));
    }

    #[test]
    fn a_refresh_asks_at_once_but_not_twice_in_a_breath_nor_when_throttled() {
        let mut poller = Poller::default();
        let found = [account("/a", Credentials::Token("t".into()))];
        let start = Instant::now();
        poller.look(&found, true, false, start, |_| Ok(report(1)));
        poller.look(&found, true, true, start + SOONEST / 2, |_| panic!("asked twice in a breath"));
        let mut asked = false;
        poller.look(&found, true, true, start + SOONEST, |_| {
            asked = true;
            Err(UsageProblem::Refused { status: 429 })
        });
        assert!(asked);
        poller.look(&found, true, true, start + SOONEST * 3, |_| panic!("asked while throttled"));
    }
}
