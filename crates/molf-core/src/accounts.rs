//! What a client says of a host's agents' accounts — Claude Code's (D295,
//! D341) and Codex's (D370): what an account is called, how worrying its
//! numbers are, how old they are, which other account to offer when the one
//! in use is all but spent, and what a switch does. The window's switcher
//! and the phone's pill read the same daemon's `Accounts` and must not
//! disagree about any of it, so the rules are here and each client only
//! draws them.
//!
//! Not an automaton: functions of what the daemon said and, where age
//! matters, of a `now` the caller passes in — no clock here.

use molf_proto::{Account, Accounts, Provider, UsageReport};
pub use molf_proto::{NEW_ACCOUNT_NAME_MAX, account_name_ok, new_account_name_ok};

/// Whether choosing an account of `provider` moves the sessions already
/// running: Claude Code's do (D295), Codex's keep the account they started
/// on and only new runs take the choice (D371). The window's and the
/// phone's hints say it from here.
pub fn switch_moves_sessions(provider: Provider) -> bool {
    match provider {
        Provider::Claude => true,
        Provider::Codex => false,
    }
}

/// From this much of a limit used on, the bar warns; from [`FULL`], it is
/// all but gone — and another account is offered.
pub const WARN: f32 = 70.0;
pub const FULL: f32 = 90.0;

/// An answer older than this is said to be from then.
pub const STALE_SECS: u64 = 10 * 60;

/// How a limit stands, for its colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Fine,
    /// [`WARN`] or more used.
    Warn,
    /// [`FULL`] or more used.
    Full,
}

pub fn level(percent: f32) -> Level {
    match percent {
        p if p >= FULL => Level::Full,
        p if p >= WARN => Level::Warn,
        _ => Level::Fine,
    }
}

/// What an account is called: its address, else its directory's name.
pub fn label(account: &Account) -> String {
    account.email.clone().unwrap_or_else(|| {
        account.dir.as_path().file_name().map_or_else(|| account.dir.display(), |n| n.to_string_lossy().into_owned())
    })
}

/// What an account is called where there is little room — the switch
/// offered at the foot of the list: the address up to its `@`, else the
/// directory's name.
pub fn short_label(account: &Account) -> String {
    match account.email.as_deref().and_then(|email| email.split_once('@')) {
        Some((local, _)) if !local.is_empty() => local.to_string(),
        _ => label(account),
    }
}

/// The most used of an account's limits, in percent; `None` without an
/// answer.
pub fn most_used(account: &Account) -> Option<f32> {
    let report = account.usage.report.as_ref()?;
    report
        .five_hour
        .iter()
        .chain(report.seven_day.iter())
        .chain(report.scoped.iter().map(|s| &s.limit))
        .map(|l| l.percent)
        .reduce(f32::max)
}

/// Another account to offer when the active one is all but used up: the
/// least used of those known to have room, with how much of it is used,
/// rounded. Offered, never taken: the person chooses.
pub fn suggestion(accounts: &Accounts) -> Option<(&Account, u64)> {
    let active = accounts.list.iter().find(|a| a.dir == accounts.active)?;
    if most_used(active)? < FULL {
        return None;
    }
    accounts
        .list
        .iter()
        .filter(|a| a.dir != accounts.active)
        .filter_map(|a| Some((a, most_used(a)?)))
        .filter(|(_, used)| *used < FULL)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(a, used)| (a, rounded(used)))
}

/// How old an answer is, in whole minutes, once it is old enough to say
/// so; `None` while it is fresh. `now` in seconds since the epoch.
pub fn stale_minutes(report: &UsageReport, now: u64) -> Option<u64> {
    let age = now.saturating_sub(report.at);
    (age >= STALE_SECS).then_some(age / 60)
}

/// A percentage as a person reads it: whole, and never below zero.
pub fn rounded(percent: f32) -> u64 {
    percent.max(0.0).round() as u64
}

#[cfg(test)]
mod tests {
    use molf_proto::{Limit, Usage, WirePath};

    use super::*;

    fn account(dir: &str, five: Option<f32>, week: Option<f32>) -> Account {
        let limit = |percent| Limit { percent, resets_at: None };
        Account {
            dir: WirePath::from(dir),
            email: None,
            plan: None,
            default: dir.ends_with(".claude"),
            usage: Usage {
                report: (five.is_some() || week.is_some()).then(|| UsageReport {
                    at: 0,
                    five_hour: five.map(limit),
                    seven_day: week.map(limit),
                    scoped: Vec::new(),
                }),
                problem: None,
            },
        }
    }

    fn accounts(active: &str, list: Vec<Account>) -> Accounts {
        Accounts {
            automatic: None,
            auto_switch_blocked: None,
            folders: Default::default(),
            list,
            active: WirePath::from(active),
            moves: Vec::new(),
        }
    }

    #[test]
    fn another_account_is_offered_only_when_this_one_is_all_but_used() {
        let list = vec![account("/h/.claude", Some(40.0), Some(95.0)), account("/h/.claude-b", Some(12.0), Some(30.4))];
        let held = accounts("/h/.claude", list.clone());
        let (other, used) = suggestion(&held).unwrap();
        assert_eq!((other.dir.0.to_str(), used), (Some("/h/.claude-b"), 30));
        // Room left: nothing offered.
        assert!(suggestion(&accounts("/h/.claude-b", list)).is_none());
        // Every other one full or unknown: nothing offered either.
        let list = vec![account("/h/.claude", Some(100.0), None), account("/h/.claude-b", None, Some(99.0))];
        assert!(suggestion(&accounts("/h/.claude", list)).is_none());
        let list = vec![account("/h/.claude", Some(100.0), None), account("/h/.claude-c", None, None)];
        assert!(suggestion(&accounts("/h/.claude", list)).is_none());
    }

    #[test]
    fn an_account_is_its_address_else_its_folder() {
        let mut named = account("/h/.claude-secondary", None, None);
        assert_eq!(label(&named), ".claude-secondary");
        named.email = Some("me@example.com".into());
        assert_eq!(label(&named), "me@example.com");
        assert_eq!(short_label(&named), "me");
        named.email = Some("@odd".into());
        assert_eq!(short_label(&named), "@odd", "nothing before the @: the whole address");
        named.email = None;
        assert_eq!(short_label(&named), ".claude-secondary");
    }

    #[test]
    fn a_limit_warns_from_seventy_and_is_full_from_ninety() {
        assert_eq!(
            [level(0.0), level(69.9), level(70.0), level(89.9), level(90.0), level(130.0)],
            [Level::Fine, Level::Fine, Level::Warn, Level::Warn, Level::Full, Level::Full]
        );
    }

    #[test]
    fn an_answer_is_stale_after_ten_minutes() {
        let report = UsageReport { at: 1000, five_hour: None, seven_day: None, scoped: Vec::new() };
        assert_eq!(stale_minutes(&report, 1000 + STALE_SECS - 1), None);
        assert_eq!(stale_minutes(&report, 1000 + STALE_SECS), Some(10));
        assert_eq!(stale_minutes(&report, 1000 + 3600 + 59), Some(60));
        assert_eq!(stale_minutes(&report, 0), None, "an answer from a clock ahead of ours is fresh");
    }

    #[test]
    fn only_a_claude_code_switch_moves_the_running_sessions() {
        assert!(switch_moves_sessions(Provider::Claude));
        assert!(!switch_moves_sessions(Provider::Codex));
    }
}
