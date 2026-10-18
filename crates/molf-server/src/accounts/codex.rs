//! Codex's accounts on disk (D370).
//!
//! An account is a `CODEX_HOME`: `~/.codex` is the default — what `codex`
//! uses with the variable unset — and every `~/.codex-<name>` with an
//! `auth.json` is another. Backups (`.codex.bak`, `.codex-old-backup`) are
//! not accounts. The default is listed whenever the folder is there, logged
//! in or not, so a host with Codex says so; another folder only once its
//! login has been written — a login started from the window and not
//! finished is not an account yet.
//!
//! What a login is, is `auth.json` (codex-cli 0.163):
//! `{auth_mode, OPENAI_API_KEY, tokens: {id_token, access_token,
//! refresh_token, account_id}, last_refresh}`. The tokens are JWTs whose
//! claims say the address (`email`), the plan
//! (`https://api.openai.com/auth`.`chatgpt_plan_type`) and the access
//! token's expiry (`exp`). The claims are read, never trusted: the
//! signature is not checked, and nothing but a label and the moment to stop
//! asking rests on them. Codex keeps its login in the system keyring when
//! told to; such a home has no `auth.json`, and its usage is unknown here.
//!
//! The daemon never refreshes a token. Codex rotates its refresh token on
//! every refresh, so a refresh by anybody else logs Codex itself out; an
//! expired access token waits until `codex` runs on the account again.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde_json::Value;

use super::{Credentials, Found, Secret, json, named_dirs};

/// The claims' namespace for the ChatGPT account: plan, account id.
const AUTH_CLAIMS: &str = "https://api.openai.com/auth";

/// The claims' namespace for the person: the access token's address.
const PROFILE_CLAIMS: &str = "https://api.openai.com/profile";

/// The accounts under `home`, the default first, then by name. `now_ms` is
/// the clock tokens expire by.
pub fn discover(home: &Path, now_ms: u64) -> Vec<Found> {
    let mut found = Vec::new();
    let default = home.join(".codex");
    if default.is_dir() {
        found.push(read(default, true, now_ms));
    }
    for dir in named_dirs(home, ".codex").into_iter().filter(|dir| dir.join("auth.json").is_file()) {
        found.push(read(dir, false, now_ms));
    }
    found
}

fn read(dir: PathBuf, default: bool, now_ms: u64) -> Found {
    let Some(auth) = json(&dir.join("auth.json")) else {
        return Found { dir, default, email: None, plan: None, credentials: Credentials::None };
    };
    let tokens = auth.get("tokens");
    let token = |name: &str| tokens.and_then(|t| t.get(name)).and_then(Value::as_str).filter(|t| !t.is_empty());
    let access = token("access_token");
    let access_claims = access.and_then(claims);
    let id_claims = token("id_token").and_then(claims);
    let both = [id_claims.as_ref(), access_claims.as_ref()];
    let email = both
        .iter()
        .flatten()
        .find_map(|claims| {
            claims
                .get("email")
                .or_else(|| claims.get(PROFILE_CLAIMS).and_then(|profile| profile.get("email")))
                .and_then(Value::as_str)
        })
        .map(str::to_string);
    // The access token's first: it is the one Codex renews every few days,
    // so a plan changed since the login shows there before the id token.
    let plan = [access_claims.as_ref(), id_claims.as_ref()]
        .iter()
        .flatten()
        .find_map(|claims| claims.get(AUTH_CLAIMS)?.get("chatgpt_plan_type")?.as_str())
        .filter(|plan| !plan.is_empty())
        .map(str::to_string);
    let api_key = auth.get("OPENAI_API_KEY").and_then(Value::as_str).is_some_and(|key| !key.is_empty());
    let mode = auth.get("auth_mode").and_then(Value::as_str);
    let credentials = match access {
        _ if mode == Some("apikey") => Credentials::ApiKey,
        Some(access) => match access_claims.as_ref().and_then(|claims| claims.get("exp")).and_then(Value::as_u64) {
            Some(exp) if exp.saturating_mul(1000) <= now_ms => Credentials::Expired,
            _ => Credentials::Token(Secret {
                token: access.to_string(),
                account_id: token("account_id").map(str::to_string).or_else(|| {
                    access_claims
                        .as_ref()
                        .and_then(|claims| claims.get(AUTH_CLAIMS)?.get("chatgpt_account_id")?.as_str())
                        .map(str::to_string)
                }),
            }),
        },
        None if api_key => Credentials::ApiKey,
        None => Credentials::None,
    };
    Found { dir, default, email, plan, credentials }
}

/// The claims of a JWT, `header.claims.signature`, unchecked. `None` for
/// anything not shaped like one.
fn claims(token: &str) -> Option<Value> {
    let mut parts = token.split('.');
    let (_, middle, _) = (parts.next()?, parts.next()?, parts.next()?);
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::URL_SAFE,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let bytes = engine.decode(middle).ok()?;
    serde_json::from_slice::<Value>(&bytes).ok().filter(Value::is_object)
}

#[cfg(test)]
pub(crate) mod tests {
    use base64::Engine as _;
    use serde_json::json;

    use super::*;

    const NOW: u64 = 1_790_000_000_000;

    /// A token shaped like Codex's, with `claims`, signed by nobody.
    pub(crate) fn jwt(claims: &Value) -> String {
        let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        format!("{}.{}.not-a-signature", engine.encode(r#"{"alg":"none"}"#), engine.encode(claims.to_string()))
    }

    /// `auth.json` of a ChatGPT login: the address in the id token, the
    /// plan and the expiry (seconds) in the access token.
    pub(crate) fn chatgpt_login(email: &str, plan: &str, exp: u64, secret: &str) -> String {
        let id = jwt(&json!({"email": email, "exp": 1, AUTH_CLAIMS: {"chatgpt_plan_type": "free"}}));
        let access = jwt(&json!({
            "exp": exp,
            "secret": secret,
            AUTH_CLAIMS: {"chatgpt_plan_type": plan, "chatgpt_account_id": "from-claims"},
            PROFILE_CLAIMS: {"email": "profile@example.com"},
        }));
        json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": {"id_token": id, "access_token": access, "refresh_token": "rt-never-used", "account_id": "acc-1"},
            "last_refresh": "2026-10-18T00:00:00Z",
        })
        .to_string()
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn the_default_and_the_named_homes_are_found_and_backups_are_not() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        // The default, never logged in here: listed, without a token.
        std::fs::create_dir_all(h.join(".codex/sessions")).unwrap();
        write(&h.join(".codex-work/auth.json"), &chatgpt_login("work@example.com", "pro", NOW / 1000 + 3600, "s1"));
        write(&h.join(".codex-old/auth.json"), &chatgpt_login("old@example.com", "plus", NOW / 1000 - 1, "s2"));
        write(&h.join(".codex-key/auth.json"), r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-key"}"#);
        // Not accounts: backups, a login not finished, a file, Claude's.
        write(&h.join(".codex-bak/auth.json"), "{}");
        write(&h.join(".codex.bak/auth.json"), "{}");
        write(&h.join(".codex-work.bak/auth.json"), "{}");
        write(&h.join(".codex-old-backup/auth.json"), "{}");
        std::fs::create_dir_all(h.join(".codex-half")).unwrap();
        write(&h.join(".codex-file"), "{}");
        write(&h.join(".claude-x/.claude.json"), "{}");

        let found = discover(h, NOW);
        let dirs: Vec<&Path> = found.iter().map(|f| f.dir.as_path()).collect();
        assert_eq!(dirs, [h.join(".codex"), h.join(".codex-key"), h.join(".codex-old"), h.join(".codex-work")]);
        let [default, key, old, work] = &found[..] else { unreachable!() };
        assert!(default.default && !work.default);
        assert_eq!((default.email.as_deref(), &default.credentials), (None, &Credentials::None));
        assert_eq!(key.credentials, Credentials::ApiKey);
        assert_eq!((old.email.as_deref(), &old.credentials), (Some("old@example.com"), &Credentials::Expired));
        assert_eq!((work.email.as_deref(), work.plan.as_deref()), (Some("work@example.com"), Some("pro")));
        let Credentials::Token(secret) = &work.credentials else { panic!("{:?}", work.credentials) };
        assert_eq!(secret.account_id.as_deref(), Some("acc-1"));
        assert!(claims(&secret.token).unwrap()["secret"] == "s1");
        // Neither a token nor the refresh token is ever printed.
        let printed = format!("{found:?}");
        assert!(!printed.contains(&secret.token) && !printed.contains("rt-never-used"), "{printed}");
    }

    #[test]
    fn an_older_login_says_less_and_is_still_an_account() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        // No id token, no expiry, no account id: the access token's own
        // claims answer, and with none it is good until refused.
        let access =
            jwt(&json!({PROFILE_CLAIMS: {"email": "p@example.com"}, AUTH_CLAIMS: {"chatgpt_account_id": "c"}}));
        write(&h.join(".codex/auth.json"), &json!({"tokens": {"access_token": access}}).to_string());
        // Not a JWT at all, and unreadable JSON.
        write(&h.join(".codex-opaque/auth.json"), r#"{"tokens": {"access_token": "opaque"}}"#);
        write(&h.join(".codex-broken/auth.json"), "{not json");
        let found = discover(h, NOW);
        assert_eq!(found[0].email.as_deref(), Some("p@example.com"));
        let Credentials::Token(secret) = &found[0].credentials else { panic!() };
        assert_eq!(secret.account_id.as_deref(), Some("c"));
        assert_eq!((&found[1].dir, &found[1].credentials), (&h.join(".codex-broken"), &Credentials::None));
        assert_eq!(found[2].credentials, Credentials::Token(Secret { token: "opaque".into(), account_id: None }));
        assert!(discover(&h.join("nowhere"), NOW).is_empty());
    }
}
