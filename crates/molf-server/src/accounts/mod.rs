//! The agents' accounts on this host — Claude Code's (D295) and Codex's
//! (D370): which configuration directories there are, which one new runs
//! start on, what each one's limits are, and, for Claude Code, moving
//! running sessions onto the chosen one.
//!
//! An account is a directory the CLI is pointed at by a variable:
//! `CLAUDE_CONFIG_DIR` for Claude Code (`claude`), `CODEX_HOME` for Codex
//! (`codex`). The default is the directory the CLI uses with no variable —
//! `~/.claude`, `~/.codex` — and every `~/.claude-<name>` or `~/.codex-<name>`
//! with a login in it is another; backups are not accounts
//! (`molf_proto::account_name_ok`).
//!
//! Everything here happens on the host: the tokens are read here, used
//! here for the usage request, and never go further — not to a client, not
//! to the log. A client is told directories, e-mail addresses, plans and
//! numbers.
//!
//! The pieces: what both providers share (this file), what is found on
//! disk for each (`claude`, `codex`), the usage requests and their answers
//! (`usage`, `codex_usage`), the thread that asks them (`poll`), and the move
//! of a running Claude Code session (`moves`). The hub's side — the state
//! clients hold, when a session moves, a new account's login — is
//! `hub/accounts.rs` and `hub/login.rs`.

pub mod automatic;
pub mod claude;
pub mod codex;
pub mod codex_usage;
pub mod moves;
pub mod poll;
pub mod projects;
pub mod startup;
pub mod usage;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

pub use claude::account_of;
use molf_agents::Agent;
use molf_platform::Dirs;
use molf_proto::Provider;

use crate::signal::Signal;

/// One account as found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub dir: PathBuf,
    pub default: bool,
    pub email: Option<String>,
    /// The plan as the login says it (Codex's `chatgpt_plan_type`).
    pub plan: Option<String>,
    pub credentials: Credentials,
}

/// What the account's login holds. The token stays in this process.
#[derive(Clone, PartialEq, Eq)]
pub enum Credentials {
    /// No login, or none with a token: never logged in here, or a macOS
    /// host, where Claude Code keeps it in the Keychain.
    None,
    /// Its own expiry has passed; the CLI renews it when it next runs.
    Expired,
    /// A login with an API key: paid per request, no plan limits to ask.
    ApiKey,
    Token(Secret),
}

/// A token, and the account it speaks for where the service wants that
/// said too (Codex's `ChatGPT-Account-Id`).
#[derive(Clone, PartialEq, Eq)]
pub struct Secret {
    pub token: String,
    pub account_id: Option<String>,
}

impl Secret {
    pub fn bearer(token: impl Into<String>) -> Self {
        Self { token: token.into(), account_id: None }
    }
}

/// Never the token itself, not even in a debug print.
impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Credentials::None => "None",
            Credentials::Expired => "Expired",
            Credentials::ApiKey => "ApiKey",
            Credentials::Token(_) => "Token(…)",
        })
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// The accounts of `provider` under `home`, the default first, then by
/// name. `now_ms` is the clock tokens expire by.
pub fn discover(provider: Provider, home: &Path, now_ms: u64) -> Vec<Found> {
    match provider {
        Provider::Claude => claude::discover(home, now_ms),
        Provider::Codex => codex::discover(home, now_ms),
    }
}

/// The agent whose shim reads a provider's choice.
pub fn agent(provider: Provider) -> Agent {
    match provider {
        Provider::Claude => Agent::Claude,
        Provider::Codex => Agent::Codex,
    }
}

/// The entries of `home` named `<folder>-<name>` with a good name
/// (`molf_proto::account_name_ok`) that are directories, by name.
fn named_dirs(home: &Path, folder: &str) -> Vec<PathBuf> {
    let prefix = format!("{folder}-");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix(prefix.as_str()))
                .is_some_and(molf_proto::account_name_ok)
        })
        .map(|entry| entry.path())
        .filter(|dir| dir.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Whether two spellings name one directory: by what they lead to when
/// both exist, as written otherwise.
pub fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The person's choice of one provider's account, kept where it survives
/// a restart, and mirrored where the shim reads it on every launch of the
/// CLI.
pub struct Choice {
    /// `claude-account` or `codex-account` in the state directory: the
    /// choice itself.
    kept: PathBuf,
    /// The file of that name in the runtime directory, beside the shims
    /// (`molf_agents::account_file`): empty for the default.
    mirror: PathBuf,
}

impl Choice {
    pub fn new(dirs: &Dirs, provider: Provider) -> Self {
        let agent = agent(provider);
        Self {
            kept: dirs.state.join(format!("{}-account", agent.name())),
            mirror: molf_agents::account_file(&dirs.runtime, agent),
        }
    }

    /// What was chosen last, if anything ever was.
    pub fn read(&self) -> Option<PathBuf> {
        let text = std::fs::read_to_string(&self.kept).ok()?;
        let line = text.lines().next()?.trim_end();
        (!line.is_empty()).then(|| PathBuf::from(line))
    }

    /// Writes the choice down, and what the shim reads: `dir`, or nothing
    /// when it is the default — the default is no variable at all, since
    /// `CLAUDE_CONFIG_DIR=~/.claude` would read `~/.claude/.claude.json`
    /// instead of `~/.claude.json` (for Codex the two are the same, and
    /// nothing is the plainer of them).
    pub fn write(&self, dir: &Path, default: bool) -> std::io::Result<()> {
        let line = format!("{}\n", dir.display());
        molf_platform::atomic::write(&self.kept, line.as_bytes())?;
        self.mirror(dir, default)
    }

    /// The shim's copy, as the daemon starts: the runtime directory may be
    /// new since the choice was made.
    pub fn mirror(&self, dir: &Path, default: bool) -> std::io::Result<()> {
        let line = if default { String::new() } else { format!("{}\n", dir.display()) };
        molf_platform::atomic::write(&self.mirror, line.as_bytes())
    }
}

/// One provider's accounts as the hub holds them: the choice, and what
/// clients were told last.
pub struct Side {
    pub choice: Choice,
    pub projects: Mutex<projects::Projects>,
    pub automatic: Mutex<automatic::Policy>,
    /// What clients were told last (`DaemonState::accounts` or
    /// `codex_accounts`). Written only under the registry lock, which a
    /// subscriber's snapshot is taken under: lock order is `registry`, then
    /// this.
    pub shown: Mutex<molf_proto::Accounts>,
}

impl Side {
    fn new(dirs: &Dirs, provider: Provider) -> Self {
        let projects = projects::Projects::open(dirs, provider);
        let mut shown = molf_proto::Accounts::default();
        shown.folders.projects = projects.list.clone();
        Self {
            choice: Choice::new(dirs, provider),
            projects: Mutex::new(projects),
            shown: Mutex::new(shown),
            automatic: Mutex::new(automatic::Policy::open(&dirs.state, provider)),
        }
    }
}

/// What the hub keeps of the accounts besides what clients were told: the
/// home they are looked for in, each provider's side, and the poller's
/// wake-up.
pub struct Accounts {
    pub home: Option<PathBuf>,
    pub claude: Side,
    pub codex: Side,
    /// Wakes the poller: a window came, a refresh was asked, the choice
    /// changed, a login was started.
    pub wake: Arc<Signal>,
    forced: AtomicBool,
    /// Until when a new account's login is waited for (`AddAccount`): the
    /// directories are looked at every few seconds rather than every minute,
    /// so the account is listed soon after its login lands.
    expected: Mutex<Option<Instant>>,
}

impl Accounts {
    pub fn new(dirs: &Dirs) -> Self {
        Self {
            home: dirs.home.clone(),
            claude: Side::new(dirs, Provider::Claude),
            codex: Side::new(dirs, Provider::Codex),
            wake: Default::default(),
            forced: AtomicBool::new(false),
            expected: Mutex::new(None),
        }
    }

    pub fn side(&self, provider: Provider) -> &Side {
        match provider {
            Provider::Claude => &self.claude,
            Provider::Codex => &self.codex,
        }
    }

    /// The usage of every account now, not at its next turn.
    pub fn refresh(&self) {
        self.forced.store(true, Ordering::Release);
        self.wake.raise();
    }

    pub fn take_forced(&self) -> bool {
        self.forced.swap(false, Ordering::AcqRel)
    }

    /// A login is under way: the directories are looked at often until
    /// `until`.
    pub fn expect(&self, until: Instant) {
        let mut expected = self.expected.lock().unwrap();
        *expected = Some(expected.map_or(until, |was| was.max(until)));
        drop(expected);
        self.wake.raise();
    }

    pub fn expecting(&self, now: Instant) -> bool {
        self.expected.lock().unwrap().is_some_and(|until| now < until)
    }
}

/// The active account among `found`: the chosen one while it is there,
/// else the default, else the first. `None` with no account at all.
pub fn active<'a>(found: &'a [Found], chosen: Option<&Path>) -> Option<&'a Found> {
    chosen
        .and_then(|chosen| found.iter().find(|f| same_dir(&f.dir, chosen)))
        .or_else(|| found.iter().find(|f| f.default))
        .or_else(|| found.first())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(dir: &str, default: bool) -> Found {
        Found { dir: dir.into(), default, email: None, plan: None, credentials: Credentials::None }
    }

    #[test]
    fn the_active_account_is_the_choice_while_it_is_there() {
        let home = tempfile::tempdir().unwrap();
        let (main, secondary) = (home.path().join(".claude"), home.path().join(".claude-secondary"));
        let found = [found(main.to_str().unwrap(), true), found(secondary.to_str().unwrap(), false)];
        assert_eq!(active(&found, Some(&secondary)).unwrap().dir, secondary);
        assert!(active(&found, None).unwrap().default);
        assert!(active(&found, Some(Path::new("/gone/.claude-x"))).unwrap().default);
        assert!(active(&[], None).is_none());
    }

    #[test]
    fn each_choice_survives_and_the_shim_reads_the_default_as_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
        let claude = Choice::new(&dirs, Provider::Claude);
        let codex = Choice::new(&dirs, Provider::Codex);
        assert_eq!((claude.read(), codex.read()), (None, None));
        claude.write(Path::new("/home/u/.claude-secondary"), false).unwrap();
        codex.write(Path::new("/home/u/.codex-work"), false).unwrap();
        assert_eq!(claude.read().as_deref(), Some(Path::new("/home/u/.claude-secondary")));
        assert_eq!(codex.read().as_deref(), Some(Path::new("/home/u/.codex-work")));
        let mirror = |agent| std::fs::read_to_string(molf_agents::account_file(&dirs.runtime, agent)).unwrap();
        assert_eq!(mirror(Agent::Claude), "/home/u/.claude-secondary\n");
        assert_eq!(mirror(Agent::Codex), "/home/u/.codex-work\n");
        assert!(dirs.state.join("codex-account").is_file());
        codex.write(Path::new("/home/u/.codex"), true).unwrap();
        assert_eq!(codex.read().as_deref(), Some(Path::new("/home/u/.codex")));
        assert_eq!(mirror(Agent::Codex), "");
        assert_eq!(mirror(Agent::Claude), "/home/u/.claude-secondary\n", "one provider's choice is its own");
    }

    #[test]
    fn a_secret_is_never_printed() {
        let credentials = Credentials::Token(Secret { token: "sk-hidden".into(), account_id: Some("acc".into()) });
        let printed = format!("{credentials:?} {:?}", Secret::bearer("sk-hidden"));
        assert!(!printed.contains("sk-hidden"), "{printed}");
    }

    #[test]
    fn a_login_is_expected_until_its_time_is_up() {
        let temp = tempfile::tempdir().unwrap();
        let accounts = Accounts::new(&Dirs::new(temp.path().join("c"), temp.path().join("s"), temp.path().join("r")));
        let now = Instant::now();
        assert!(!accounts.expecting(now));
        accounts.expect(now + std::time::Duration::from_secs(60));
        accounts.expect(now + std::time::Duration::from_secs(10));
        assert!(accounts.expecting(now + std::time::Duration::from_secs(30)), "a later login keeps the longer wait");
        assert!(!accounts.expecting(now + std::time::Duration::from_secs(60)));
    }
}
