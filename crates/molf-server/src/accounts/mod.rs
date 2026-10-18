//! The Claude Code accounts of this host (D295): which configuration
//! directories there are, which one new runs start on, what each one's
//! limits are, and moving running sessions onto the chosen one.
//!
//! An account is a directory: `~/.claude` is the default — what Claude
//! Code uses with no `CLAUDE_CONFIG_DIR`, its account file beside it as
//! `~/.claude.json` — and every `~/.claude-<name>` holding a `.claude.json`
//! or a `.credentials.json` is another, its account file inside. Backups
//! (`.claude-x.bak`, `.claude-bak`) are not accounts.
//!
//! Everything here happens on the host: the tokens are read here, used
//! here for the usage request, and never go further — not to a client, not
//! to the log. A client is told directories, e-mail addresses and numbers.
//!
//! The pieces: what is found on disk (this file), the usage request and its
//! answer (`usage`), the thread that asks it (`poll`), and the move of a
//! running session (`moves`). The hub's side — the state clients hold and
//! when a session moves — is `hub/accounts.rs`.

pub mod moves;
pub mod poll;
pub mod usage;

use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use molf_platform::Dirs;
use serde_json::Value;

use crate::signal::Signal;

/// One account as found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub dir: PathBuf,
    pub default: bool,
    pub email: Option<String>,
    pub credentials: Credentials,
}

/// What `.credentials.json` holds. The token stays in this process.
#[derive(Clone, PartialEq, Eq)]
pub enum Credentials {
    /// No file, or none with a token: never logged in here, or a macOS
    /// host, where Claude Code keeps it in the Keychain.
    None,
    /// Its own expiry has passed; Claude Code renews it when it next runs.
    Expired,
    Token(String),
}

/// Never the token itself, not even in a debug print.
impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Credentials::None => "None",
            Credentials::Expired => "Expired",
            Credentials::Token(_) => "Token(…)",
        })
    }
}

/// The accounts under `home`, the default first, then by name. `now_ms` is
/// the clock tokens expire by.
pub fn discover(home: &Path, now_ms: u64) -> Vec<Found> {
    let mut found = Vec::new();
    let default = home.join(".claude");
    let default_file = home.join(".claude.json");
    if default.is_dir() || default_file.is_file() {
        found.push(read(default, &default_file, true, now_ms));
    }
    let mut others: Vec<PathBuf> = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(is_account_name))
        .map(|entry| entry.path())
        .filter(|dir| dir.is_dir() && (dir.join(".claude.json").is_file() || dir.join(".credentials.json").is_file()))
        .collect();
    others.sort();
    for dir in others {
        let file = dir.join(".claude.json");
        found.push(read(dir, &file, false, now_ms));
    }
    found
}

/// `.claude-<name>`: a name of letters, digits, `-` and `_`, and not a
/// backup — which is what people call a copy they keep (`.claude-bak`,
/// `.claude-old-backup`); a dot in it (`.claude-x.bak`) is no account
/// either.
fn is_account_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(".claude-") else { return false };
    let lower = rest.to_ascii_lowercase();
    !rest.is_empty()
        && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !lower.contains("bak")
        && !lower.contains("backup")
}

fn read(dir: PathBuf, account_file: &Path, default: bool, now_ms: u64) -> Found {
    let email = json(account_file)
        .and_then(|value| value.pointer("/oauthAccount/emailAddress").and_then(Value::as_str).map(str::to_string));
    let credentials = credentials(&dir.join(".credentials.json"), now_ms);
    Found { dir, default, email, credentials }
}

fn json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// `claudeAiOauth.accessToken`, unless `expiresAt` (milliseconds) is past.
fn credentials(path: &Path, now_ms: u64) -> Credentials {
    let Some(oauth) = json(path).and_then(|value| value.get("claudeAiOauth").cloned()) else {
        return Credentials::None;
    };
    let Some(token) = oauth.get("accessToken").and_then(Value::as_str).filter(|t| !t.is_empty()) else {
        return Credentials::None;
    };
    match oauth.get("expiresAt").and_then(Value::as_u64) {
        Some(expires) if expires <= now_ms => Credentials::Expired,
        _ => Credentials::Token(token.to_string()),
    }
}

/// The config directory a conversation's file is in:
/// `<dir>/projects/<project>/<id>.jsonl` gives `<dir>`. `None` for a file
/// laid out otherwise, which is then nobody's to move.
pub fn account_of(transcript: &Path) -> Option<&Path> {
    let project = transcript.parent()?;
    let projects = project.parent()?;
    (projects.file_name()? == "projects").then_some(())?;
    projects.parent()
}

/// Whether two spellings name one directory: by what they lead to when
/// both exist, as written otherwise.
pub fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The person's choice of account, kept where it survives a restart, and
/// mirrored where the shim reads it on every launch of `claude`.
pub struct Choice {
    /// `claude-account` in the state directory: the choice itself.
    kept: PathBuf,
    /// `claude-account` in the runtime directory, beside the shims
    /// (`molf_agents::account_file`): empty for the default.
    mirror: PathBuf,
}

impl Choice {
    pub fn new(dirs: &Dirs) -> Self {
        Self { kept: dirs.state.join("claude-account"), mirror: molf_agents::account_file(&dirs.runtime) }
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
    /// instead of `~/.claude.json`.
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

/// What the hub keeps of the accounts besides what clients were told: the
/// home they are looked for in, the choice, and the poller's wake-up.
pub struct Accounts {
    pub home: Option<PathBuf>,
    pub choice: Choice,
    /// What clients were told last (`DaemonState::accounts`). Written only
    /// under the registry lock, which a subscriber's snapshot is taken
    /// under: lock order is `registry`, then this.
    pub shown: Mutex<molf_proto::Accounts>,
    /// Wakes the poller: a window came, a refresh was asked, the choice
    /// changed.
    pub wake: std::sync::Arc<Signal>,
    forced: AtomicBool,
}

impl Accounts {
    pub fn new(dirs: &Dirs) -> Self {
        Self {
            home: dirs.home.clone(),
            choice: Choice::new(dirs),
            shown: Mutex::new(molf_proto::Accounts::default()),
            wake: Default::default(),
            forced: AtomicBool::new(false),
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

    const NOW: u64 = 1_790_000_000_000;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The owner's server, as it is: two accounts, backups beside them.
    fn home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        write(&h.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"main@example.com"},"projects":{}}"#);
        write(
            &h.join(".claude/.credentials.json"),
            &format!(r#"{{"claudeAiOauth":{{"accessToken":"sk-main","expiresAt":{}}}}}"#, NOW + 60_000),
        );
        write(&h.join(".claude-secondary/.claude.json"), r#"{"oauthAccount":{"emailAddress":"second@example.com"}}"#);
        write(
            &h.join(".claude-secondary/.credentials.json"),
            &format!(r#"{{"claudeAiOauth":{{"accessToken":"sk-second","expiresAt":{}}}}}"#, NOW - 1),
        );
        // Not accounts: backups, a dot in the name, an empty directory, a file.
        write(&h.join(".claude-secondary.bak/.claude.json"), "{}");
        write(&h.join(".claude-bak/.claude.json"), "{}");
        write(&h.join(".claude.bak/.claude.json"), "{}");
        write(&h.join(".claude-backup-2026/.credentials.json"), "{}");
        std::fs::create_dir_all(h.join(".claude-empty")).unwrap();
        write(&h.join(".claude-file"), "{}");
        home
    }

    #[test]
    fn the_default_and_the_named_accounts_are_found_and_backups_are_not() {
        let home = home();
        let found = discover(home.path(), NOW);
        let dirs: Vec<&Path> = found.iter().map(|f| f.dir.as_path()).collect();
        assert_eq!(dirs, [home.path().join(".claude"), home.path().join(".claude-secondary")]);
        assert!(found[0].default && !found[1].default);
        assert_eq!(found[0].email.as_deref(), Some("main@example.com"));
        assert_eq!(found[1].email.as_deref(), Some("second@example.com"));
        assert_eq!(found[0].credentials, Credentials::Token("sk-main".into()));
        assert_eq!(found[1].credentials, Credentials::Expired);
        // A token is never printed, whoever prints the account.
        assert!(!format!("{found:?}").contains("sk-main"));
    }

    #[test]
    fn an_account_without_credentials_is_listed_with_none() {
        let home = tempfile::tempdir().unwrap();
        // A macOS host: the token is in the Keychain, the account file is not.
        write(&home.path().join(".claude.json"), r#"{"oauthAccount":{}}"#);
        let found = discover(home.path(), NOW);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].email.as_deref(), &found[0].credentials), (None, &Credentials::None));
        // Nothing at all: no accounts, not an error.
        assert!(discover(&home.path().join("nowhere"), NOW).is_empty());
    }

    #[test]
    fn the_active_account_is_the_choice_while_it_is_there() {
        let home = home();
        let found = discover(home.path(), NOW);
        let secondary = home.path().join(".claude-secondary");
        assert_eq!(active(&found, Some(&secondary)).unwrap().dir, secondary);
        assert!(active(&found, None).unwrap().default);
        assert!(active(&found, Some(Path::new("/gone/.claude-x"))).unwrap().default);
        assert!(active(&[], None).is_none());
    }

    #[test]
    fn a_conversation_file_names_its_account() {
        let path = Path::new("/home/u/.claude-secondary/projects/-home-u-src/abc.jsonl");
        assert_eq!(account_of(path), Some(Path::new("/home/u/.claude-secondary")));
        assert_eq!(account_of(Path::new("/home/u/elsewhere/abc.jsonl")), None);
        assert_eq!(account_of(Path::new("abc.jsonl")), None);
    }

    #[test]
    fn the_choice_survives_and_the_shim_reads_the_default_as_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let dirs = Dirs::new(temp.path().join("config"), temp.path().join("state"), temp.path().join("run"));
        let choice = Choice::new(&dirs);
        assert_eq!(choice.read(), None);
        choice.write(Path::new("/home/u/.claude-secondary"), false).unwrap();
        assert_eq!(choice.read().as_deref(), Some(Path::new("/home/u/.claude-secondary")));
        let mirror = molf_agents::account_file(&dirs.runtime);
        assert_eq!(std::fs::read_to_string(&mirror).unwrap(), "/home/u/.claude-secondary\n");
        choice.write(Path::new("/home/u/.claude"), true).unwrap();
        assert_eq!(choice.read().as_deref(), Some(Path::new("/home/u/.claude")));
        assert_eq!(std::fs::read_to_string(&mirror).unwrap(), "");
    }
}
