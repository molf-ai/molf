//! A new account (D372, D375): `AddAccount` makes its folder, opens a
//! terminal in home on that account and types the CLI's login there. The
//! rest is the person's — Claude Code's `/login`, Codex's browser or device
//! code — and the poller lists the account once its login lands in the
//! folder.
//!
//! The terminal itself is on the new account: the account's variable
//! (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`) is in its environment from the
//! start, so the shell has it exported whatever its flavour, and every
//! `claude` or `codex` started in that tab is on the new account — a login
//! tried again, `codex login --device-auth` after the browser's way could
//! not come back to a remote host, the agent itself once signed in. The
//! shim lets a variable the shell has win over the window's choice (D370).
//! A line with the variable in front of the command alone set it for that
//! one command: a second try in the same tab logged into the account in
//! use and replaced its login.
//!
//! The line is still typed with the variable in front, where the person
//! sees which account the login is for, and typed at a shell rather than
//! run as the terminal's own program: a login that fails leaves its words
//! on the screen instead of a terminal that ended. The daemon types it and
//! not the window: only the host knows its shell's flavour
//! (`moves::command_line`), and only the host can make the folder.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use molf_proto::{CallError, ErrorCode, Provider, SessionInfo, Theme};

use super::{Hub, sessions::Born};
use crate::accounts::{self, Credentials, moves, same_dir};

/// How long a login is waited for with the directories looked at every few
/// seconds: a browser sign-in with a second factor fits.
const LOGIN_WAIT: Duration = Duration::from_secs(10 * 60);

/// What the CLI of `provider` reads its account from.
fn account_variable(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "CLAUDE_CONFIG_DIR",
        Provider::Codex => "CODEX_HOME",
    }
}

/// The line that starts a login at `shell` with the account in `dir`:
/// Claude Code itself, whose `/login` the person then types — it has no
/// login command of its own a shell can run — or `codex login`. The
/// variable in front says the account; the terminal has it already.
pub(super) fn login_line(provider: Provider, shell: &str, dir: &Path) -> String {
    let dir = dir.to_string_lossy();
    let variable = (account_variable(provider), dir.as_ref());
    match provider {
        Provider::Claude => moves::command_line(shell, variable, "claude", &[]),
        Provider::Codex => moves::command_line(shell, variable, "codex", &["login".into()]),
    }
}

impl Hub {
    /// `AddAccount`: the folder of the account `name` of `provider` made,
    /// and a terminal in home on that account, called `title`, with its
    /// login typed at the prompt. The terminal is what is answered; the
    /// account follows when its login lands.
    pub fn add_account(
        self: &Arc<Self>,
        provider: Provider,
        name: &str,
        title: Option<String>,
        (cols, rows): (u16, u16),
        theme: Option<(u64, Theme)>,
    ) -> Result<SessionInfo, CallError> {
        if !molf_proto::new_account_name_ok(name) {
            return Err(CallError::new(ErrorCode::Unsupported).with_message("not a name for an account"));
        }
        let home = self
            .accounts
            .home
            .clone()
            .and_then(|home| molf_platform::system::canonical(&home).ok())
            .filter(|home| home.is_dir())
            .ok_or_else(|| CallError::failed("this host has no home folder to keep an account in"))?;
        let dir = home.join(format!("{}-{name}", provider.folder()));
        // A folder that is already logged in is an account: a second login
        // there would replace it. One begun and not finished is tried again.
        let logged_in = accounts::discover(provider, &home, now_ms())
            .into_iter()
            .any(|found| same_dir(&found.dir, &dir) && !matches!(found.credentials, Credentials::None));
        if logged_in {
            return Err(CallError::new(ErrorCode::Unsupported).with_message("already an account"));
        }
        make_private_dir(&dir).map_err(|error| CallError::failed(format!("{}: {error}", dir.display())))?;
        let env = vec![(account_variable(provider).to_string(), dir.to_string_lossy().into_owned())];
        let entry = self.bear(
            Born {
                id: None,
                name: title,
                pinned: false,
                cwd: home,
                program: None,
                args: Vec::new(),
                env,
                cols,
                rows,
                restoring: false,
                profile: None,
            },
            theme,
        )?;
        self.keep();
        tracing::info!(session = %entry.id, ?provider, account = %dir.display(), "a new account's login started");
        self.type_at_prompt(entry.clone(), "login", move |shell| login_line(provider, shell, &dir));
        self.accounts.expect(Instant::now() + LOGIN_WAIT);
        Ok(entry.info())
    }
}

/// The account's folder, readable by its owner only — what Codex and Claude
/// Code make theirs — and made before the login: Codex will not start on a
/// `CODEX_HOME` that does not exist.
fn make_private_dir(dir: &PathBuf) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(dir) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(()),
        made => made,
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_line_names_the_account_first_in_each_shells_words() {
        let codex = Path::new("/home/u/.codex-work");
        assert_eq!(login_line(Provider::Codex, "zsh", codex), " CODEX_HOME=/home/u/.codex-work codex login");
        assert_eq!(login_line(Provider::Codex, "nu", codex), " env CODEX_HOME=/home/u/.codex-work codex login");
        assert_eq!(
            login_line(Provider::Claude, "fish", Path::new("/home/my u/.claude-b")),
            " CLAUDE_CONFIG_DIR='/home/my u/.claude-b' claude"
        );
        assert_eq!(
            login_line(Provider::Claude, "bash", Path::new("/h/.claude-b")),
            " CLAUDE_CONFIG_DIR=/h/.claude-b claude"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_is_made_for_its_owner_only_and_may_be_there_already() {
        use std::os::unix::fs::PermissionsExt as _;
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".codex-work");
        make_private_dir(&dir).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        make_private_dir(&dir).unwrap();
        let file = home.path().join(".codex-file");
        std::fs::write(&file, "").unwrap();
        assert!(make_private_dir(&file).is_err(), "a file in the way is not a folder");
    }
}
