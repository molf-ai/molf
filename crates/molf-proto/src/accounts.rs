//! The Claude Code accounts of a host (D295): which config directories it
//! has, how much of each one's limits is used, which one new runs get, and
//! which running sessions are still on their way to it.
//!
//! All of it is the host's daemon's: it reads the directories, asks the
//! usage of each account with that account's own token — which never leaves
//! the host — and moves the sessions. A window sends one call and shows what
//! comes back, so two windows and a phone never disagree about it.

use serde::{Deserialize, Serialize};

use crate::{path::WirePath, session::SessionId};

/// `DaemonState::accounts`, replaced whole by `StateChange::accounts`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Accounts {
    /// The default first, then by directory name.
    pub list: Vec<ClaudeAccount>,
    /// The `dir` of the account new Claude Code runs on this host start on.
    /// Empty while the host has no account at all.
    pub active: WirePath,
    /// Claude Code sessions not on `active` yet, and where each one is.
    /// Empty when every session is where it should be.
    pub moves: Vec<Move>,
}

/// One Claude Code configuration directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaudeAccount {
    /// The directory: what `CLAUDE_CONFIG_DIR` names, and the account's id
    /// in calls.
    pub dir: WirePath,
    /// `oauthAccount.emailAddress` of the account's file, when it says one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// `~/.claude`: what Claude Code uses with no `CLAUDE_CONFIG_DIR` at all.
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
    /// No `.credentials.json` with a token: never logged in here, or a
    /// macOS host, where Claude Code keeps it in the Keychain.
    NoCredentials,
    /// The token's own expiry has passed. Claude Code renews it the next
    /// time it runs on this account; the daemon never does — a renewal
    /// would end Claude Code's own login.
    Expired,
    /// The service answered with this status: 401 for a token it no
    /// longer takes, 429 for too many questions.
    Refused { status: u16 },
    /// The request did not get through, or the answer was not readable;
    /// the transport's words, for a "details".
    Unreachable { detail: String },
}

/// A Claude Code session on its way to the active account.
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
    /// It could not be moved; it runs on where it was.
    Failed { why: MoveFailure },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MoveFailure {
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
