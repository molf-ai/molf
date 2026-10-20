//! A host's agents' accounts as the phone shows them — Claude Code's (D295,
//! D341) and Codex's (D370, D374): what its daemon last said, read into
//! what the interface draws — names, plans, the two limits and a model's
//! week, how old or why missing, the account to offer, the sessions still
//! moving. The rules are `molf_core::accounts`, the window's too; the words
//! are the interface's.
//!
//! Read-only but for one choice: `set_account` asks the daemon, which
//! writes it down, moves Claude Code's sessions and tells every window and
//! phone.

use molf_core::accounts as rules;
use molf_proto::{Account, Accounts, Limit, MoveFailure, MoveState, Provider, UsageProblem};

/// Whose accounts: the agent CLI (`molf_proto::Provider`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum AccountProvider {
    Claude,
    Codex,
}

impl From<AccountProvider> for Provider {
    fn from(provider: AccountProvider) -> Self {
        match provider {
            AccountProvider::Claude => Provider::Claude,
            AccountProvider::Codex => Provider::Codex,
        }
    }
}

/// What `Core::accounts` hands out.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostAccounts {
    pub provider: AccountProvider,
    /// Whether choosing another account moves the running sessions —
    /// Claude Code's — or only new runs take it — Codex's (D371): what the
    /// sheet's hint and its question say.
    pub moves_sessions: bool,
    /// The default first, then by directory name.
    pub list: Vec<AccountInfo>,
    /// Another account with room, offered while the active one is all but
    /// used up; `None` otherwise. Offered, never taken.
    pub suggestion: Option<AccountSuggestion>,
    pub moves: AccountMoves,
    pub automatic: Option<AutomaticAccountSwitch>,
    pub auto_switch_blocked: Option<AutoSwitchBlocked>,
    pub projects: Vec<ProjectAccount>,
    pub project_limits: Vec<ProjectAccountLimit>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ProjectAccount {
    pub folder: String,
    pub account: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ProjectAccountLimit {
    pub folder: String,
    pub account: String,
    pub window: UsageWindow,
    pub percent: f32,
    pub resets_at: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum UsageWindow {
    FiveHour,
    SevenDay,
}

impl From<molf_proto::UsageWindow> for UsageWindow {
    fn from(window: molf_proto::UsageWindow) -> Self {
        match window {
            molf_proto::UsageWindow::FiveHour => Self::FiveHour,
            molf_proto::UsageWindow::SevenDay => Self::SevenDay,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AutomaticAccountSwitch {
    pub from: String,
    pub to: String,
    pub window: UsageWindow,
    pub percent: f32,
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AutoSwitchBlocked {
    pub window: UsageWindow,
    pub percent: f32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AccountInfo {
    /// The account's directory on the host: its id for `set_account`.
    pub dir: String,
    /// What it is called: its address, else its directory's name. Data,
    /// not a label of ours.
    pub label: String,
    pub email: Option<String>,
    /// The plan as the service names it (Codex's `pro`): data, not a label.
    pub plan: Option<String>,
    /// `~/.claude`, what Claude Code uses with nothing chosen.
    pub default: bool,
    /// New and running Claude Code sessions on the host are on it.
    pub active: bool,
    /// The rolling five hours.
    pub five_hour: Option<UsageLimit>,
    /// The week, all models together.
    pub week: Option<UsageLimit>,
    /// A model's own week — Fable's, when the plan has one.
    pub models: Vec<ModelLimit>,
    pub usage: UsageState,
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct UsageLimit {
    /// Used, in percent as the service says it: above 100 when it says so.
    pub percent: f32,
    /// The same, whole and never below zero, as a person reads it.
    pub rounded: u32,
    pub level: UsageLevel,
    /// When it starts over, in seconds since the epoch.
    pub resets_at: Option<u64>,
}

/// How a limit stands, for its colour (`molf_core::accounts::level`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum UsageLevel {
    Fine,
    /// 70 % or more used.
    Warn,
    /// 90 % or more used.
    Full,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ModelLimit {
    /// The model's name as the service writes it: data, not a label.
    pub model: String,
    pub limit: UsageLimit,
}

/// How much is known of an account's limits: a problem first, else how
/// old the last answer is — as the window says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum UsageState {
    /// The last answer is recent.
    Fresh,
    /// Nothing has come yet.
    Checking,
    /// The last answer is this old: the daemon has not asked since, or
    /// the service has not answered.
    Stale { minutes: u32 },
    /// No login token on the host — never logged in there, or a macOS
    /// host, which keeps it in the Keychain.
    NoCredentials,
    /// Unknown until the CLI runs on the account again and renews it.
    Expired,
    /// Logged in with an API key: no plan limits to show (Codex, D370).
    ApiKey,
    /// The service said no, with this status.
    Refused { status: u16 },
    /// The service did not answer.
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AccountSuggestion {
    pub dir: String,
    pub label: String,
    /// How much of it is used, at its most used limit, whole.
    pub percent: u32,
}

/// The Claude Code sessions of the host not on the active account yet.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountMoves {
    /// Busy: each moves when its turn ends.
    pub after_turn: u32,
    /// Being stopped and started again on the account now.
    pub moving: u32,
    /// Stayed where they were, each with its name and why.
    pub failed: Vec<MoveFailed>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MoveFailed {
    pub session: u64,
    pub name: String,
    pub why: MoveWhy,
}

/// Why a session stayed: `molf_proto::MoveFailure`, its details left to
/// the daemon's log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MoveWhy {
    Startup,
    /// Claude Code is the session's own program, or behind tmux or ssh:
    /// there is no shell to start it again at.
    NoShell,
    /// Run with `-p`: nothing to resume.
    NotInteractive,
    /// Its conversation's file is not where Claude Code said.
    NoTranscript,
    /// Asked to stop, it was still there after the wait.
    DidNotStop,
    /// Its conversation could not be copied.
    Copy,
}

impl HostAccounts {
    /// `accounts` as the daemon said them; `now` in seconds since the
    /// epoch, `name` a session's name by its id. `None` while there is no
    /// account to show.
    pub fn new(
        accounts: &Accounts,
        provider: AccountProvider,
        now: u64,
        name: impl Fn(u64) -> Option<String>,
    ) -> Option<Self> {
        if accounts.list.is_empty() {
            return None;
        }
        let list = accounts.list.iter().map(|account| AccountInfo::new(account, account.dir == accounts.active, now));
        let suggestion = rules::suggestion(accounts).map(|(account, percent)| AccountSuggestion {
            dir: account.dir.0.to_string_lossy().into_owned(),
            label: rules::label(account),
            percent: percent.min(u32::MAX as u64) as u32,
        });
        let count = |want: fn(&MoveState) -> bool| accounts.moves.iter().filter(|m| want(&m.state)).count() as u32;
        let failed = accounts
            .moves
            .iter()
            .filter_map(|m| match &m.state {
                MoveState::Failed { why } => Some(MoveFailed {
                    session: m.session.0,
                    name: name(m.session.0).unwrap_or_default(),
                    why: MoveWhy::from(why),
                }),
                _ => None,
            })
            .collect();
        Some(Self {
            projects: accounts
                .folders
                .projects
                .iter()
                .map(|p| ProjectAccount { folder: p.folder.display(), account: p.account.display() })
                .collect(),
            project_limits: accounts
                .folders
                .project_limits
                .iter()
                .map(|p| ProjectAccountLimit {
                    folder: p.folder.display(),
                    account: p.account.display(),
                    window: p.window.into(),
                    percent: p.percent,
                    resets_at: p.resets_at,
                })
                .collect(),
            automatic: accounts.automatic.as_ref().map(|reason| AutomaticAccountSwitch {
                from: reason.from.as_path().to_string_lossy().into_owned(),
                to: reason.to.as_path().to_string_lossy().into_owned(),
                window: reason.window.into(),
                percent: reason.percent,
                at: reason.at,
            }),
            auto_switch_blocked: accounts
                .auto_switch_blocked
                .as_ref()
                .map(|reason| AutoSwitchBlocked { window: reason.window.into(), percent: reason.percent }),
            provider,
            moves_sessions: rules::switch_moves_sessions(provider.into()),
            list: list.collect(),
            suggestion,
            moves: AccountMoves {
                after_turn: count(|s| matches!(s, MoveState::AfterTurn)),
                moving: count(|s| matches!(s, MoveState::Moving)),
                failed,
            },
        })
    }
}

impl AccountInfo {
    fn new(account: &Account, active: bool, now: u64) -> Self {
        let report = account.usage.report.as_ref();
        let usage = match &account.usage.problem {
            Some(UsageProblem::NoCredentials) => UsageState::NoCredentials,
            Some(UsageProblem::Expired) => UsageState::Expired,
            Some(UsageProblem::ApiKey) => UsageState::ApiKey,
            Some(UsageProblem::Refused { status }) => UsageState::Refused { status: *status },
            Some(UsageProblem::Unreachable { .. }) => UsageState::Unreachable,
            None => match report {
                None => UsageState::Checking,
                Some(report) => match rules::stale_minutes(report, now) {
                    Some(minutes) => UsageState::Stale { minutes: minutes.min(u32::MAX as u64) as u32 },
                    None => UsageState::Fresh,
                },
            },
        };
        Self {
            dir: account.dir.0.to_string_lossy().into_owned(),
            label: rules::label(account),
            email: account.email.clone(),
            plan: account.plan.clone(),
            default: account.default,
            active,
            five_hour: report.and_then(|r| r.five_hour).map(UsageLimit::from),
            week: report.and_then(|r| r.seven_day).map(UsageLimit::from),
            models: report
                .map(|r| r.scoped.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|scoped| ModelLimit { model: scoped.name.clone(), limit: scoped.limit.into() })
                .collect(),
            usage,
        }
    }
}

impl From<Limit> for UsageLimit {
    fn from(limit: Limit) -> Self {
        Self {
            percent: limit.percent,
            rounded: rules::rounded(limit.percent).min(u32::MAX as u64) as u32,
            level: match rules::level(limit.percent) {
                rules::Level::Fine => UsageLevel::Fine,
                rules::Level::Warn => UsageLevel::Warn,
                rules::Level::Full => UsageLevel::Full,
            },
            resets_at: limit.resets_at,
        }
    }
}

impl From<&MoveFailure> for MoveWhy {
    fn from(why: &MoveFailure) -> Self {
        match why {
            MoveFailure::Startup => MoveWhy::Startup,
            MoveFailure::NoShell => MoveWhy::NoShell,
            MoveFailure::NotInteractive => MoveWhy::NotInteractive,
            MoveFailure::NoTranscript => MoveWhy::NoTranscript,
            MoveFailure::DidNotStop => MoveWhy::DidNotStop,
            MoveFailure::Copy { .. } => MoveWhy::Copy,
        }
    }
}

#[cfg(test)]
mod tests {
    use molf_proto::{Move, ScopedLimit, SessionId, Usage, UsageReport, WirePath};

    use super::*;

    const NOW: u64 = 1_792_400_000;

    fn limit(percent: f32) -> Limit {
        Limit { percent, resets_at: Some(NOW + 3600) }
    }

    fn account(dir: &str, email: Option<&str>, report: Option<UsageReport>) -> Account {
        Account {
            dir: WirePath::from(dir),
            email: email.map(str::to_string),
            plan: None,
            default: dir.ends_with(".claude"),
            usage: Usage { report, problem: None },
        }
    }

    fn report(at: u64, five: f32, week: f32) -> UsageReport {
        UsageReport { at, five_hour: Some(limit(five)), seven_day: Some(limit(week)), scoped: Vec::new() }
    }

    #[test]
    fn automatic_choices_and_blocked_reasons_are_exported_for_both_providers() {
        let accounts = Accounts {
            folders: Box::new(molf_proto::ProjectAccounts {
                projects: vec![molf_proto::ProjectAccount { folder: "/project".into(), account: "/a".into() }],
                project_limits: vec![molf_proto::ProjectAccountLimit {
                    folder: "/project".into(),
                    account: "/a".into(),
                    window: molf_proto::UsageWindow::FiveHour,
                    percent: 96.0,
                    resets_at: Some(NOW + 3600),
                }],
            }),
            list: vec![account("/a", None, Some(report(NOW, 96.0, 20.0)))],
            active: WirePath::from("/a"),
            automatic: Some(molf_proto::AutomaticSwitch {
                moves: Box::default(),
                from: WirePath::from("/b"),
                to: WirePath::from("/a"),
                window: molf_proto::UsageWindow::SevenDay,
                percent: 97.0,
                at: NOW,
            }),
            auto_switch_blocked: Some(molf_proto::AutoSwitchBlocked {
                window: molf_proto::UsageWindow::FiveHour,
                percent: 96.0,
            }),
            ..Default::default()
        };
        for provider in [AccountProvider::Claude, AccountProvider::Codex] {
            let shown = HostAccounts::new(&accounts, provider, NOW, |_| None).unwrap();
            assert_eq!(shown.automatic.unwrap().from, "/b");
            assert_eq!(shown.auto_switch_blocked.unwrap().window, UsageWindow::FiveHour);
            assert_eq!(shown.projects, [ProjectAccount { folder: "/project".into(), account: "/a".into() }]);
            assert!((shown.project_limits[0].percent - 96.0).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn the_accounts_are_read_with_their_limits_levels_and_age() {
        let mut fable = report(NOW - 60, 93.4, 41.0);
        fable.scoped.push(ScopedLimit { name: "Fable".into(), limit: limit(72.0) });
        let mut refused = account("/h/.claude-c", None, Some(report(NOW - 3600, 5.0, 5.0)));
        refused.usage.problem = Some(UsageProblem::Refused { status: 429 });
        let accounts = Accounts {
            automatic: None,
            auto_switch_blocked: None,
            folders: Default::default(),
            list: vec![
                account("/h/.claude", Some("main@example.com"), Some(fable)),
                account("/h/.claude-b", None, Some(report(NOW - 11 * 60, 12.0, 30.0))),
                refused,
                account("/h/.claude-d", None, None),
            ],
            active: WirePath::from("/h/.claude"),
            moves: Vec::new(),
        };
        let shown = HostAccounts::new(&accounts, AccountProvider::Claude, NOW, |_| None).unwrap();
        let [main, second, third, fourth] = &shown.list[..] else { panic!("{shown:?}") };
        assert_eq!((main.label.as_str(), main.active, main.default), ("main@example.com", true, true));
        let five = main.five_hour.unwrap();
        assert_eq!((five.rounded, five.level, five.resets_at), (93, UsageLevel::Full, Some(NOW + 3600)));
        assert_eq!(main.week.map(|w| (w.rounded, w.level)), Some((41, UsageLevel::Fine)));
        assert_eq!(main.models[0].model, "Fable");
        assert_eq!(main.models[0].limit.level, UsageLevel::Warn);
        assert_eq!(main.usage, UsageState::Fresh);
        assert_eq!((second.label.as_str(), second.active), (".claude-b", false));
        assert_eq!(second.usage, UsageState::Stale { minutes: 11 });
        assert_eq!(third.usage, UsageState::Refused { status: 429 }, "a problem is said before the age");
        assert_eq!(fourth.usage, UsageState::Checking);
        // The active one is all but spent: the least used with room is
        // offered.
        assert_eq!(
            shown.suggestion,
            Some(AccountSuggestion { dir: "/h/.claude-c".into(), label: ".claude-c".into(), percent: 5 })
        );
    }

    #[test]
    fn the_moves_are_counted_and_the_failed_named() {
        let accounts = Accounts {
            automatic: None,
            auto_switch_blocked: None,
            folders: Default::default(),
            list: vec![account("/h/.claude", None, None)],
            active: WirePath::from("/h/.claude"),
            moves: vec![
                Move { session: SessionId(1), state: MoveState::AfterTurn },
                Move { session: SessionId(2), state: MoveState::AfterTurn },
                Move { session: SessionId(3), state: MoveState::Moving },
                Move { session: SessionId(4), state: MoveState::Failed { why: MoveFailure::NoShell } },
            ],
        };
        let shown =
            HostAccounts::new(&accounts, AccountProvider::Claude, NOW, |id| (id == 4).then(|| "tmux".to_string()))
                .unwrap();
        assert_eq!(shown.moves.after_turn, 2);
        assert_eq!(shown.moves.moving, 1);
        assert_eq!(shown.moves.failed, [MoveFailed { session: 4, name: "tmux".into(), why: MoveWhy::NoShell }]);
        assert_eq!(shown.suggestion, None, "nothing known of the active one: nothing offered");
    }

    #[test]
    fn a_host_without_accounts_has_nothing_to_show() {
        assert_eq!(HostAccounts::new(&Accounts::default(), AccountProvider::Claude, NOW, |_| None), None);
    }

    /// D370, D371: Codex's accounts read alike, their plans carried, an API
    /// key said as such — and a switch is said to move nothing.
    #[test]
    fn codex_accounts_say_their_plan_and_that_a_switch_moves_nothing() {
        let mut work = account("/h/.codex-work", Some("work@example.com"), Some(report(NOW, 10.0, 20.0)));
        work.plan = Some("pro".into());
        let mut key = account("/h/.codex-key", None, None);
        key.usage.problem = Some(UsageProblem::ApiKey);
        let accounts = Accounts {
            automatic: None,
            auto_switch_blocked: None,
            folders: Default::default(),
            list: vec![key, work],
            active: WirePath::from("/h/.codex-work"),
            moves: Vec::new(),
        };
        let shown = HostAccounts::new(&accounts, AccountProvider::Codex, NOW, |_| None).unwrap();
        assert_eq!((shown.provider, shown.moves_sessions), (AccountProvider::Codex, false));
        assert_eq!(shown.list[0].usage, UsageState::ApiKey);
        assert_eq!((shown.list[1].plan.as_deref(), shown.list[1].active), (Some("pro"), true));
        let claude = HostAccounts::new(&accounts, AccountProvider::Claude, NOW, |_| None).unwrap();
        assert!(claude.moves_sessions);
    }
}
