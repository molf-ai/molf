//! Automatic account choice and persistent reset-period hysteresis (D422).

use molf_platform::persist::{self, Loaded, Versioned, Writer};
use molf_proto::{
    Account, Accounts, AutoSwitchBlocked, AutomaticSwitch, Limit, Provider, UsageReport, UsageWindow, WirePath,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

const FRESH_SECONDS: u64 = 600;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cooldown {
    pub dir: WirePath,
    pub until: u64,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct History {
    pub version: u32,
    pub cooldowns: Vec<Cooldown>,
}
impl Versioned for History {
    const VERSION: u32 = 1;
}

pub struct Policy {
    pub history: History,
    pub writer: Option<Writer>,
    path: std::path::PathBuf,
}

impl Policy {
    pub fn open(state: &Path, provider: Provider) -> Self {
        let path = state.join(format!("{}-auto-switch.json", super::agent(provider).name()));
        let (history, writer) = match persist::load::<History>(&path) {
            Loaded::Ok(history, clearance) => (history, Some(Writer::start(clearance))),
            Loaded::Absent(clearance) => (History::default(), Some(Writer::start(clearance))),
            Loaded::SetAside { clearance, reason, .. } => {
                tracing::warn!(?provider, "auto-switch history set aside: {reason}");
                (History::default(), Some(Writer::start(clearance)))
            }
            Loaded::Kept { reason } => {
                tracing::warn!(?provider, "auto-switch disabled: history cannot be read: {reason}");
                (History::default(), None)
            }
        };
        Self { history, writer, path }
    }

    pub fn save(&self) -> bool {
        let expected = History { version: History::VERSION, cooldowns: self.history.cooldowns.clone() };
        if let Some(writer) = &self.writer {
            writer.save(&expected);
            writer.flush();
        }
        // Flush is bounded for orderly shutdown. Verify its result before
        // a switch relies on the exclusion surviving a restart.
        std::fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<History>(&bytes).ok())
            .is_some_and(|saved| saved == expected)
    }
}

pub enum Decision {
    None,
    Blocked(AutoSwitchBlocked),
    Switch { reason: AutomaticSwitch, until: u64 },
}

fn fresh(account: &Account, now: u64) -> Option<&UsageReport> {
    if account.usage.problem.is_some() {
        return None;
    }
    account.usage.report.as_ref().filter(|r| r.at <= now && now - r.at <= FRESH_SECONDS)
}

fn current(limit: Limit, now: u64) -> bool {
    limit.percent.is_finite() && limit.percent >= 0.0 && limit.resets_at.is_none_or(|reset| reset > now)
}

/// Folder choices are pinned by the person. Report a fresh threshold
/// crossing without changing the mapping or enrolling its sessions in moves.
pub fn project_limits(accounts: &Accounts, threshold: f32, now: u64) -> Vec<molf_proto::ProjectAccountLimit> {
    if threshold <= 0.0 {
        return Vec::new();
    }
    accounts
        .folders
        .projects
        .iter()
        .filter_map(|project| {
            let account = accounts.list.iter().find(|a| a.dir == project.account)?;
            let report = fresh(account, now)?;
            let (window, limit) =
                [(UsageWindow::FiveHour, report.five_hour), (UsageWindow::SevenDay, report.seven_day)]
                    .into_iter()
                    .filter_map(|(window, limit)| Some((window, limit?)))
                    .filter(|(_, limit)| current(*limit, now) && limit.percent >= threshold)
                    .max_by(|a, b| a.1.percent.total_cmp(&b.1.percent))?;
            Some(molf_proto::ProjectAccountLimit {
                folder: project.folder.clone(),
                account: project.account.clone(),
                window,
                percent: limit.percent,
                resets_at: limit.resets_at,
            })
        })
        .collect()
}

pub fn decide(accounts: &Accounts, cooldowns: &[Cooldown], threshold: f32, now: u64) -> Decision {
    if threshold <= 0.0 {
        return Decision::None;
    }
    let Some(active) = accounts.list.iter().find(|a| a.dir == accounts.active) else { return Decision::None };
    let Some(report) = fresh(active, now) else { return Decision::None };
    let crossed: Vec<_> =
        [(UsageWindow::FiveHour, report.five_hour, 5 * 3600), (UsageWindow::SevenDay, report.seven_day, 7 * 86400)]
            .into_iter()
            .filter_map(|(window, limit, period)| {
                let limit = limit.filter(|l| current(*l, now) && l.percent >= threshold)?;
                Some((window, limit, limit.resets_at.unwrap_or(now.saturating_add(period))))
            })
            .collect();
    let Some(&(window, limit, _)) = crossed.iter().max_by(|a, b| a.1.percent.total_cmp(&b.1.percent)) else {
        return Decision::None;
    };
    // The most constrained window determines room: ample hourly quota
    // cannot make an almost exhausted weekly quota a useful destination.
    let candidate = accounts
        .list
        .iter()
        .filter_map(|account| {
            if account.dir == accounts.active || cooldowns.iter().any(|c| c.dir == account.dir && c.until > now) {
                return None;
            }
            let report = fresh(account, now)?;
            let (five, week) = (report.five_hour?, report.seven_day?);
            if !current(five, now) || !current(week, now) || five.percent >= threshold || week.percent >= threshold {
                return None;
            }
            Some((account, five.percent.max(week.percent)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.dir.as_path().cmp(b.0.dir.as_path())));
    match candidate {
        None => Decision::Blocked(AutoSwitchBlocked { window, percent: limit.percent }),
        Some((account, _)) => Decision::Switch {
            reason: AutomaticSwitch {
                from: active.dir.clone(),
                to: account.dir.clone(),
                window,
                percent: limit.percent,
                at: now,
                moves: Box::default(),
            },
            until: crossed.iter().map(|c| c.2).max().unwrap(),
        },
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    const NOW: u64 = 1000;

    fn account(dir: &str, five: f32, week: f32) -> Account {
        Account {
            dir: WirePath::from(dir),
            email: None,
            plan: None,
            default: false,
            usage: molf_proto::Usage {
                problem: None,
                report: Some(UsageReport {
                    at: NOW,
                    five_hour: Some(Limit { percent: five, resets_at: Some(NOW + 100) }),
                    seven_day: Some(Limit { percent: week, resets_at: Some(NOW + 1000) }),
                    scoped: Vec::new(),
                }),
            },
        }
    }
    fn state(five: f32, week: f32) -> Accounts {
        Accounts {
            active: WirePath::from("/a"),
            list: vec![account("/a", five, week), account("/b", 20.0, 30.0), account("/c", 10.0, 20.0)],
            ..Default::default()
        }
    }

    #[test]
    fn project_limits_need_fresh_usage_and_never_change_a_choice() {
        let mut accounts = state(95.0, 10.0);
        accounts.folders.projects.push(molf_proto::ProjectAccount { folder: "/project".into(), account: "/a".into() });
        assert!((project_limits(&accounts, 95.0, NOW)[0].percent - 95.0).abs() < f32::EPSILON);
        assert!(project_limits(&accounts, 0.0, NOW).is_empty());
        assert!(project_limits(&accounts, 96.0, NOW).is_empty());
        assert!(project_limits(&accounts, 95.0, NOW + 101).is_empty(), "the reset has passed");
        accounts.list[0].usage.problem = Some(molf_proto::UsageProblem::Expired);
        assert!(project_limits(&accounts, 95.0, NOW).is_empty());
        assert_eq!(accounts.folders.projects[0].account, WirePath::from("/a"));
    }

    #[test]
    fn either_window_triggers_at_the_threshold_and_most_room_wins() {
        for (five, week, window, until) in
            [(95.0, 10.0, UsageWindow::FiveHour, NOW + 100), (10.0, 95.0, UsageWindow::SevenDay, NOW + 1000)]
        {
            let Decision::Switch { reason, until: actual } = decide(&state(five, week), &[], 95.0, NOW) else {
                panic!()
            };
            assert_eq!(reason.to, WirePath::from("/c"));
            assert_eq!(reason.window, window);
            assert_eq!(actual, until);
        }
        assert!(matches!(decide(&state(94.9, 94.9), &[], 95.0, NOW), Decision::None));
        assert!(matches!(decide(&state(100.0, 100.0), &[], 0.0, NOW), Decision::None));
        let Decision::Switch { until, .. } = decide(&state(99.0, 95.0), &[], 95.0, NOW) else { panic!() };
        assert_eq!(until, NOW + 1000, "both crossed windows must reset before returning");
    }

    #[test]
    fn all_over_limit_stale_missing_or_cooling_accounts_do_not_switch() {
        let mut accounts = state(96.0, 30.0);
        for candidate in &mut accounts.list[1..] {
            candidate.usage.report.as_mut().unwrap().seven_day.as_mut().unwrap().percent = 95.0;
        }
        assert!(matches!(decide(&accounts, &[], 95.0, NOW), Decision::Blocked(_)));
        accounts.list = vec![account("/a", 96.0, 30.0), account("/b", 10.0, 10.0)];
        let cooldowns = [Cooldown { dir: WirePath::from("/b"), until: NOW + 20 }];
        assert!(matches!(decide(&accounts, &cooldowns, 95.0, NOW), Decision::Blocked(_)));
        assert!(matches!(decide(&accounts, &cooldowns, 95.0, NOW + 20), Decision::Switch { .. }));
        accounts.list[1].usage.report.as_mut().unwrap().seven_day = None;
        assert!(matches!(decide(&accounts, &[], 95.0, NOW), Decision::Blocked(_)));
        assert!(matches!(decide(&accounts, &[], 95.0, NOW + 601), Decision::None));
    }

    #[test]
    fn falling_usage_cannot_switch_back_before_reset_and_history_survives() {
        let state_dir = tempfile::tempdir().unwrap();
        let mut policy = Policy::open(state_dir.path(), Provider::Claude);
        let mut accounts = state(96.0, 30.0);
        accounts.list.pop();
        let Decision::Switch { reason, until } = decide(&accounts, &[], 95.0, NOW) else { panic!() };
        policy.history.cooldowns.push(Cooldown { dir: reason.from, until });
        policy.save();
        drop(policy);
        let policy = Policy::open(state_dir.path(), Provider::Claude);
        accounts.active = WirePath::from("/b");
        accounts.list[0] = account("/a", 1.0, 1.0);
        accounts.list[1] = account("/b", 97.0, 1.0);
        assert!(matches!(decide(&accounts, &policy.history.cooldowns, 95.0, NOW + 1), Decision::Blocked(_)));
        for account in &mut accounts.list {
            let report = account.usage.report.as_mut().unwrap();
            report.at = NOW + 100;
            report.five_hour.as_mut().unwrap().resets_at = Some(NOW + 200);
        }
        assert!(matches!(decide(&accounts, &policy.history.cooldowns, 95.0, NOW + 100), Decision::Switch { .. }));
        assert!(Policy::open(state_dir.path(), Provider::Codex).history.cooldowns.is_empty());
    }
}
