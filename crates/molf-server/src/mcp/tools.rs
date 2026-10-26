//! The tools: one set per connected integration, asked of the daemon at
//! every `tools/list`, so a connection made after the agent started shows
//! up the next time its client looks.
//!
//! paste.dev.su's are the CLI's `publish`, both ways it takes its input:
//! text the agent has (`paste_publish`), and a file it names
//! (`paste_publish_file`) — read here, by this process in the agent's
//! folder, so a report the agent wrote is not copied through the model
//! first. Neither deletes or changes anything, but both make something
//! public: the clients ask the person before a call, as they do for any
//! server's tool that does not say it only reads.

use std::{io::Read as _, path::Path};

use molf_platform::Dirs;
use molf_proto::{Call, CallResult, PASTEDEV, PasteKind, PasteSource};
use serde_json::{Value, json};

use crate::{
    ctl::{
        conn::Conn,
        integrations::{SERVICE_ANSWER, describe},
    },
    t,
};

const PUBLISH: &str = "paste_publish";
const PUBLISH_FILE: &str = "paste_publish_file";

/// The service's limit, read up to and one byte over.
const READ_MAX: u64 = 1_048_576;

pub fn exists(name: &str) -> bool {
    [PUBLISH, PUBLISH_FILE].contains(&name)
}

/// The integrations connected now, as the daemon says; none without a
/// daemon to ask.
fn connected(dirs: &Dirs) -> Vec<String> {
    let Ok(conn) = Conn::open(dirs, false) else { return Vec::new() };
    let answered = conn.call(Call::ListIntegrations);
    conn.close();
    match answered {
        CallResult::Integrations { list } => list.into_iter().filter(|i| i.connected).map(|i| i.id).collect(),
        _ => Vec::new(),
    }
}

fn kind_schema() -> Value {
    json!({
        "type": "string",
        "enum": PasteKind::ALL.iter().map(|kind| kind.name()).collect::<Vec<_>>(),
        "description": t!("mcp-kind-about"),
    })
}

/// The tools of what is connected. `structured`: the client speaks a
/// version with output schemas.
pub fn list(dirs: &Dirs, structured: bool) -> Vec<Value> {
    if !connected(dirs).iter().any(|id| id == PASTEDEV) {
        return Vec::new();
    }
    let annotations = |title: String| {
        json!({ "title": title, "readOnlyHint": false, "destructiveHint": false,
                "idempotentHint": false, "openWorldHint": true })
    };
    let output = json!({
        "type": "object",
        "properties": { "url": { "type": "string", "description": t!("mcp-url-about") } },
        "required": ["url"],
    });
    let mut tools = vec![
        json!({
            "name": PUBLISH,
            "description": t!("mcp-paste-publish-about"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": t!("mcp-content-about") },
                    "name": { "type": "string", "description": t!("mcp-name-about") },
                    "kind": kind_schema(),
                },
                "required": ["content"],
                "additionalProperties": false,
            },
            "annotations": annotations(t!("mcp-paste-publish-title")),
        }),
        json!({
            "name": PUBLISH_FILE,
            "description": t!("mcp-paste-publish-file-about"),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": t!("mcp-path-about") },
                    "name": { "type": "string", "description": t!("mcp-file-name-about") },
                    "kind": kind_schema(),
                },
                "required": ["path"],
                "additionalProperties": false,
            },
            "annotations": annotations(t!("mcp-paste-publish-file-title")),
        }),
    ];
    if structured {
        for tool in &mut tools {
            tool["outputSchema"] = output.clone();
        }
    }
    tools
}

/// A tool's result: its text, or why not as an error the model reads.
pub fn call(dirs: &Dirs, name: &str, arguments: &Value, structured: bool) -> Value {
    let done = match name {
        PUBLISH => publish_text(arguments),
        _ => publish_file(arguments),
    }
    .and_then(|(content, file_name, kind)| publish(dirs, content, file_name, kind));
    match done {
        Ok(url) => {
            let mut result = json!({ "content": [{ "type": "text", "text": url }], "isError": false });
            if structured {
                result["structuredContent"] = json!({ "url": url });
            }
            result
        }
        Err(why) => json!({ "content": [{ "type": "text", "text": why }], "isError": true }),
    }
}

type Paste = (String, Option<String>, Option<PasteKind>);

fn text(arguments: &Value, field: &str) -> Result<Option<String>, String> {
    match arguments.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(t!("mcp-not-text", field = field.to_string())),
    }
}

fn kind(arguments: &Value) -> Result<Option<PasteKind>, String> {
    text(arguments, "kind")?
        .map(|kind| PasteKind::from_name(&kind).ok_or_else(|| t!("mcp-bad-kind", kind = kind.clone())))
        .transpose()
}

fn publish_text(arguments: &Value) -> Result<Paste, String> {
    if !arguments.is_object() {
        return Err(t!("mcp-no-arguments"));
    }
    let content = text(arguments, "content")?.ok_or_else(|| t!("mcp-missing", field = "content"))?;
    Ok((content, text(arguments, "name")?, kind(arguments)?))
}

/// The file, read here: relative to the folder the agent started this
/// server in, which is its own.
fn publish_file(arguments: &Value) -> Result<Paste, String> {
    if !arguments.is_object() {
        return Err(t!("mcp-no-arguments"));
    }
    let path = text(arguments, "path")?.ok_or_else(|| t!("mcp-missing", field = "path"))?;
    let unreadable = |error: std::io::Error| t!("mcp-file-unreadable", path = path.clone(), error = error.to_string());
    let mut bytes = Vec::new();
    std::fs::File::open(&path).and_then(|file| file.take(READ_MAX + 1).read_to_end(&mut bytes)).map_err(unreadable)?;
    let content = String::from_utf8(bytes).map_err(|_| t!("mcp-file-not-text", path = path.clone()))?;
    let file_name = Path::new(&path).file_name().map(|name| name.to_string_lossy().into_owned());
    let name = text(arguments, "name")?.or(file_name);
    Ok((content, name, kind(arguments)?))
}

/// The daemon publishes; the token is its.
fn publish(dirs: &Dirs, content: String, name: Option<String>, kind: Option<PasteKind>) -> Result<String, String> {
    let conn = Conn::open(dirs, false).map_err(|failure| failure.message().to_string())?;
    let call = Call::PublishPaste { source: PasteSource::Text { content }, name, kind };
    let answered = conn.client.call_blocking(call, SERVICE_ANSWER);
    conn.close();
    match answered {
        CallResult::Published { url } => Ok(url),
        CallResult::Error(error) => Err(match error.integration_failure() {
            Some(failure) => describe(PASTEDEV, failure),
            None => t!("ctl-daemon-refused", error = error.to_string()),
        }),
        _ => Err(t!("cli-daemon-no-answer")),
    }
}
