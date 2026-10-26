//! `ctl integrations` (D400): what this host is connected to, connecting it
//! with a token read from a file or standard input — never a word of the
//! command line, which `ps` and a shell's history keep — and publishing.
//! Also the words for an integration's failure, each service's in its own
//! name (D459), which `molf-server mcp` says to an agent too.

use std::{io::Read as _, time::Duration};

use molf_platform::Dirs;
use molf_proto::{
    Call, CallError, CallResult, IntegrationFailure, IntegrationInfo, OPENROUTER, PASTEDEV, PasteKind, PasteSource,
    Secret,
};
use serde_json::{Value, json};

use super::{Answer, Failure, conn::Conn};
use crate::t;

/// The daemon asks the service whom the token is for, or sends a megabyte
/// to it: up to half a minute, and a little more.
pub const SERVICE_ANSWER: Duration = Duration::from_secs(45);

/// The most `publish` reads; the service takes a mebibyte.
const READ_MAX: u64 = 1_048_576;

fn info_json(info: &IntegrationInfo) -> Value {
    json!({
        "id": info.id,
        "connected": info.connected,
        "account": info.account,
        "base_url": info.base_url,
        "unverified": info.unverified,
        "problem": info.problem.as_ref().map(|problem| describe(&info.id, problem)),
    })
}

/// One line per integration for a shell: data apart by tabs, no words.
fn lines(list: &[IntegrationInfo]) -> String {
    list.iter()
        .map(|info| {
            let state = if info.connected { "connected" } else { "-" };
            let account = info.account.as_deref().unwrap_or("-");
            format!("{}\t{state}\t{account}\t{}", info.id, info.base_url.as_deref().unwrap_or("-"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The list a call answered with; a failure of `id`'s in its words.
fn listed(id: &str, result: CallResult) -> Result<Answer, Failure> {
    match result {
        CallResult::Integrations { list } => {
            let values: Vec<Value> = list.iter().map(info_json).collect();
            Ok(Answer::ok(json!({ "integrations": values }), lines(&list)))
        }
        CallResult::Error(error) => Err(failure(id, &error)),
        other => Err(super::conn::unexpected(other)),
    }
}

pub fn list(dirs: &Dirs) -> Result<Answer, Failure> {
    let conn = Conn::open(dirs, false)?;
    let answered = conn.call(Call::ListIntegrations);
    conn.close();
    // Listing is no service's: nothing of one's can fail it.
    listed("", answered)
}

pub fn connect(dirs: &Dirs, id: &str, token_file: &str, base_url: Option<String>) -> Result<Answer, Failure> {
    let token = read(token_file, 4096)?;
    // The first line: what `echo` and a file add after it is not the token's.
    let token = token.lines().next().unwrap_or_default().trim().to_string();
    let conn = Conn::open(dirs, false)?;
    let call = Call::ConnectIntegration { id: id.to_string(), token: Secret::new(token), base_url };
    let answered = conn.client.call_blocking(call, SERVICE_ANSWER);
    conn.close();
    listed(id, answered)
}

pub fn disconnect(dirs: &Dirs, id: &str) -> Result<Answer, Failure> {
    let conn = Conn::open(dirs, false)?;
    let answered = conn.call(Call::DisconnectIntegration { id: id.to_string() });
    conn.close();
    listed(id, answered)
}

pub fn publish(dirs: &Dirs, file: &str, name: Option<String>, kind: Option<PasteKind>) -> Result<Answer, Failure> {
    let content = read(file, READ_MAX + 1)?;
    // A file's own name, as `pastedev-cli publish` names it; standard input
    // none.
    let name = name.or_else(|| {
        (file != "-").then(|| std::path::Path::new(file).file_name().map(|n| n.to_string_lossy().into_owned()))?
    });
    let conn = Conn::open(dirs, false)?;
    let call = Call::PublishPaste { source: PasteSource::Text { content }, name, kind };
    let answered = conn.client.call_blocking(call, SERVICE_ANSWER);
    conn.close();
    match answered {
        CallResult::Published { url } => Ok(Answer::ok(json!({ "url": url }), url)),
        CallResult::Error(error) => Err(failure(PASTEDEV, &error)),
        other => Err(super::conn::unexpected(other)),
    }
}

/// `path`, or standard input for `-`, as text, at most `max` bytes.
fn read(path: &str, max: u64) -> Result<String, Failure> {
    let mut bytes = Vec::new();
    let read = if path == "-" {
        std::io::stdin().take(max).read_to_end(&mut bytes)
    } else {
        std::fs::File::open(path).and_then(|file| file.take(max).read_to_end(&mut bytes))
    };
    read.map_err(|error| {
        Failure::new("unreadable", 2, t!("ctl-file-unreadable", path = path.to_string(), error = error.to_string()))
    })?;
    String::from_utf8(bytes)
        .map_err(|_| Failure::new("unreadable", 2, t!("ctl-file-not-text", path = path.to_string())))
}

fn failure(id: &str, error: &CallError) -> Failure {
    match error.integration_failure() {
        Some(failure) => Failure::new("integration", 2, describe(id, failure)),
        None => super::conn::refused(error),
    }
}

/// `id`'s failure in a sentence: for a person at a terminal, and for an
/// agent that called the tool. A sentence that names the service is whole
/// for each one; any id but OpenRouter's is paste.dev.su's.
pub fn describe(id: &str, failure: &IntegrationFailure) -> String {
    let openrouter = id == OPENROUTER;
    match failure {
        IntegrationFailure::UnknownIntegration => t!("integration-unknown"),
        IntegrationFailure::NotConnected if openrouter => t!("integration-openrouter-not-connected"),
        IntegrationFailure::NotConnected => t!("integration-not-connected"),
        IntegrationFailure::BadToken => t!("integration-bad-token"),
        IntegrationFailure::BadBaseUrl => t!("integration-bad-base-url"),
        IntegrationFailure::Empty => t!("integration-empty"),
        IntegrationFailure::TooLarge { limit } => t!("integration-too-large", limit = limit.to_string()),
        IntegrationFailure::Refused { status: 401, .. } if openrouter => t!("integration-openrouter-unauthorized"),
        IntegrationFailure::Refused { status: 401, .. } => t!("integration-unauthorized"),
        IntegrationFailure::Refused { status: 429, .. } if openrouter => t!("integration-openrouter-rate-limited"),
        IntegrationFailure::Refused { status: 429, .. } => t!("integration-rate-limited"),
        IntegrationFailure::Refused { status, message: Some(message), .. } if openrouter => {
            t!("integration-openrouter-refused", status = status.to_string(), message = message.clone())
        }
        IntegrationFailure::Refused { status, message: Some(message), .. } => {
            t!("integration-refused", status = status.to_string(), message = message.clone())
        }
        IntegrationFailure::Refused { status, message: None, .. } if openrouter => {
            t!("integration-openrouter-refused-bare", status = status.to_string())
        }
        IntegrationFailure::Refused { status, message: None, .. } => {
            t!("integration-refused-bare", status = status.to_string())
        }
        IntegrationFailure::Unreachable { detail } if openrouter => {
            t!("integration-openrouter-unreachable", detail = detail.clone())
        }
        IntegrationFailure::Unreachable { detail } => t!("integration-unreachable", detail = detail.clone()),
        IntegrationFailure::Unreadable { detail } => t!("integration-unreadable", detail = detail.clone()),
    }
}
