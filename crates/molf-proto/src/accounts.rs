//! The agents' accounts of a host: Claude Code's (D295) and Codex's (D370)
//! — which configuration directories it has, how much of each one's limits
//! is used, which one new runs get, and, for Claude Code, which running
//! sessions are still on their way to it.
//!
//! All of it is the host's daemon's: it reads the directories, asks the
//! usage of each account with that account's own token — which never leaves
//! the host — and moves the sessions. A window sends one call and shows what
//! comes back, so two windows and a phone never disagree about it.
//!
//! The two providers have one shape and two places in the state
//! (`DaemonState::accounts`, `DaemonState::codex_accounts`). What differs is
//! what a switch does: a Claude Code session moves to the new account, a
//! Codex session keeps the one it started on and only new runs take the
//! choice (D371).

use serde::{Deserialize, Serialize};

use crate::{path::WirePath, session::SessionId};

/// Whose accounts: the agent CLI an account directory belongs to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// Claude Code: `~/.claude` and `~/.claude-<name>`, `CLAUDE_CONFIG_DIR`.
    #[default]
    Claude,
    /// Codex: `~/.codex` and `~/.codex-<name>`, `CODEX_HOME` (D370).
    Codex,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Claude, Provider::Codex];

    /// The entry of the home folder the default account is: `.claude`;
    /// another account is this, a dash and its name.
    pub fn folder(self) -> &'static str {
        match self {
            Provider::Claude => ".claude",
            Provider::Codex => ".codex",
        }
    }
}

/// What may follow `.claude-` or `.codex-` in an account's folder: letters,
/// digits, `-` and `_`, and not a backup — which is what people call a copy
/// they keep (`.claude-bak`, `.codex-old-backup`, `.claude-backup-2026`);
/// a dot (`.claude-x.bak`) is no account either. The daemon finds accounts
/// by it, and a new account's name is checked against it on both ends
/// (D372).
///
/// A backup is told by its words — the parts between `-` and `_` — not by
/// letters anywhere in the name (D377): `kebab` and `baker` are names a
/// person may type; a word with `backup` in it, one ending in `bak`, or
/// `bak` with a number (`bak2`) is a copy.
pub fn account_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !name.split(['-', '_']).any(backup_word)
}

fn backup_word(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    word.contains("backup")
        || word.ends_with("bak")
        || word.strip_prefix("bak").is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
}

/// The longest name `AddAccount` gives a new account: what the menu has
/// room for. Accounts found on disk are taken whatever their length.
pub const NEW_ACCOUNT_NAME_MAX: usize = 32;

/// A name `AddAccount` takes: [`account_name_ok`], and short.
pub fn new_account_name_ok(name: &str) -> bool {
    account_name_ok(name) && name.len() <= NEW_ACCOUNT_NAME_MAX
}

/// `DaemonState::accounts` and `DaemonState::codex_accounts`, each replaced
/// whole by its part of `StateChange`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Accounts {
    /// The default first, then by directory name.
    pub list: Vec<Account>,
    /// The host default for runs without a folder override. Empty while
    /// the host has no account at all.
    pub active: WirePath,
    /// Keep folder data off the stack: every state message holds both
    /// providers, and two extra vectors each would enlarge all wire enums.
    #[serde(default, flatten)]
    pub folders: Box<ProjectAccounts>,
    /// Claude Code sessions not on their effective account yet, and where each one is.
    /// Empty when every session is where it should be — and always for
    /// Codex, whose sessions are not moved (D371).
    pub moves: Vec<Move>,
    /// Last automatic switch; a manual choice clears it (D422).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic: Option<AutomaticSwitch>,
    /// The active account is at the threshold but no eligible account remains.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_switch_blocked: Option<AutoSwitchBlocked>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectAccounts {
    /// A list of pairs preserves non-UTF-8 paths in JSON and MessagePack.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<ProjectAccount>,
    /// Mapped accounts at the automatic-switch threshold: inform, never move.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_limits: Vec<ProjectAccountLimit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectAccount {
    pub folder: WirePath,
    pub account: WirePath,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectAccountLimit {
    pub folder: WirePath,
    pub account: WirePath,
    pub window: UsageWindow,
    pub percent: f32,
    pub resets_at: Option<u64>,
}

impl Accounts {
    /// The closest containing folder, comparing components, not text:
    /// `/work/app` contains `/work/app/src`, never `/work/apple`.
    pub fn project_for(&self, cwd: &std::path::Path) -> Option<&ProjectAccount> {
        self.folders
            .projects
            .iter()
            .filter(|p| cwd.starts_with(p.folder.as_path()))
            .max_by_key(|p| p.folder.as_path().components().count())
    }

    pub fn account_for(&self, cwd: &std::path::Path) -> &WirePath {
        self.project_for(cwd).map_or(&self.active, |p| &p.account)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageWindow {
    FiveHour,
    SevenDay,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomaticSwitch {
    pub from: WirePath,
    pub to: WirePath,
    pub window: UsageWindow,
    pub percent: f32,
    pub at: u64,
    /// Enrolled sessions; completion is published after startup and submit.
    /// A boxed slice keeps the two providers' state small on the wire enum stack.
    #[serde(default, skip_serializing_if = "<[AutomaticMove]>::is_empty")]
    pub moves: Box<[AutomaticMove]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomaticMove {
    pub session: SessionId,
    pub folder: WirePath,
    /// None while pending; true only after the continuation was submitted.
    pub continued: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutoSwitchBlocked {
    pub window: UsageWindow,
    pub percent: f32,
}

/// One configuration directory of an agent CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// The directory: what `CLAUDE_CONFIG_DIR` or `CODEX_HOME` names, and
    /// the account's id in calls.
    pub dir: WirePath,
    /// The account's address, when its files say one: Claude Code's
    /// `oauthAccount.emailAddress`, the claims of Codex's login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// The service's word for the account's plan, as its login says it —
    /// Codex's `chatgpt_plan_type`, `plus` or `pro`: data, not a label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// `~/.claude` or `~/.codex`: what the CLI uses with no variable at all.
    pub default: bool,
    pub usage: Usage,
}

/// What is known of an account's limits: the last answer that came, and
/// what is wrong now, each on its own — an answer an hour old next to a
/// refusal is "stale", and the window says so.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<UsageReport>,
    /// Why the last look gave nothing new; `None` when it did, or when
    /// nobody has looked yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<UsageProblem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageReport {
    /// When the service said it, in seconds since the epoch.
    pub at: u64,
    /// The rolling five-hour window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<Limit>,
    /// The week, all models together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<Limit>,
    /// Weekly limits of one model: Fable's, when the plan has one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scoped: Vec<ScopedLimit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    /// How much is used, in percent; above 100 when the service says so.
    pub percent: f32,
    /// When the window starts over, in seconds since the epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopedLimit {
    /// The model's name as the service writes it: data, not a label.
    pub name: String,
    pub limit: Limit,
}

/// Why there is no fresh usage. Codes; the words are the window's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UsageProblem {
    /// No login with a token: never logged in here, or a macOS host, where
    /// Claude Code keeps it in the Keychain.
    NoCredentials,
    /// The token's own expiry has passed. The CLI renews it the next time
    /// it runs on this account; the daemon never does — a renewal would
    /// end the CLI's own login.
    Expired,
    /// Logged in with an API key, which is paid per request and has no
    /// plan limits to show: Codex's `OPENAI_API_KEY` login (D370).
    ApiKey,
    /// The service answered with this status: 401 for a token it no
    /// longer takes, 429 for too many questions.
    Refused { status: u16 },
    /// The request did not get through, or the answer was not readable;
    /// the transport's words, for a "details".
    Unreachable { detail: String },
}

/// A Claude Code session on its way to its effective account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    pub session: SessionId,
    pub state: MoveState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MoveState {
    /// A turn is running: the session moves when it ends. A turn is never
    /// cut short for a move.
    AfterTurn,
    /// Claude Code is being stopped and started again on the account.
    Moving,
    /// The move could not finish; startup failures need attention on the target.
    Failed { why: MoveFailure },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MoveFailure {
    /// The resumed CLI did not reach a recognized input prompt in time.
    Startup,
    /// Claude Code is the session's own program, not something a shell
    /// started: there would be no prompt to start it again at.
    NoShell,
    /// Run with `-p`: it ends by itself and has nothing to resume.
    NotInteractive,
    /// Its conversation's file is not where Claude Code said.
    NoTranscript,
    /// Asked to stop, it was still there after the wait.
    DidNotStop,
    /// The conversation could not be copied; the system's words.
    Copy { detail: String },
}
