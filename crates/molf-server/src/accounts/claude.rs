//! Claude Code's accounts on disk (D295).
//!
//! `~/.claude` is the default — what Claude Code uses with no
//! `CLAUDE_CONFIG_DIR`, its account file beside it as `~/.claude.json` — and
//! every `~/.claude-<name>` holding a `.claude.json` or a `.credentials.json`
//! is another, its account file inside. Backups (`.claude-x.bak`,
//! `.claude-bak`) are not accounts.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Credentials, Found, Secret, json, named_dirs};

/// The accounts under `home`, the default first, then by name. `now_ms` is
/// the clock tokens expire by.
pub fn discover(home: &Path, now_ms: u64) -> Vec<Found> {
    let mut found = Vec::new();
    let default = home.join(".claude");
    let default_file = home.join(".claude.json");
    if default.is_dir() || default_file.is_file() {
        found.push(read(default, &default_file, true, now_ms));
    }
    let others = named_dirs(home, ".claude")
        .into_iter()
        .filter(|dir| dir.join(".claude.json").is_file() || dir.join(".credentials.json").is_file());
    for dir in others {
        let file = dir.join(".claude.json");
        found.push(read(dir, &file, false, now_ms));
    }
    found
}

fn read(dir: PathBuf, account_file: &Path, default: bool, now_ms: u64) -> Found {
    let email = json(account_file)
        .and_then(|value| value.pointer("/oauthAccount/emailAddress").and_then(Value::as_str).map(str::to_string));
    let credentials = credentials(&dir.join(".credentials.json"), now_ms);
    Found { dir, default, email, plan: None, credentials }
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
        _ => Credentials::Token(Secret::bearer(token)),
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
        // Codex's are not Claude Code's.
        write(&h.join(".codex-work/auth.json"), "{}");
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
        assert_eq!(found[0].credentials, Credentials::Token(Secret::bearer("sk-main")));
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
    fn a_conversation_file_names_its_account() {
        let path = Path::new("/home/u/.claude-secondary/projects/-home-u-src/abc.jsonl");
        assert_eq!(account_of(path), Some(Path::new("/home/u/.claude-secondary")));
        assert_eq!(account_of(Path::new("/home/u/elsewhere/abc.jsonl")), None);
        assert_eq!(account_of(Path::new("abc.jsonl")), None);
    }
}
