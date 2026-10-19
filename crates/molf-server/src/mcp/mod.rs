//! `molf-server mcp`: flof's MCP server, which agents start (D403, D404).
//!
//! The Model Context Protocol over stdio: JSON-RPC 2.0, one message per
//! line on standard input and output, nothing else ever written to standard
//! output — the log goes to standard error. What it offers is a tool per
//! connected integration of this host (`tools`); a call is one watcher
//! connection to the daemon, which holds the token and makes the request,
//! so the token never enters the agent's process tree.
//!
//! The versions are the ones Claude Code 2.1.274 knows (read out of its
//! bundle): the newest is answered unless the client asks for one of the
//! others, as the specification has it. Requests are answered in their
//! order except `tools/call`, which runs on a thread of its own — a publish
//! takes seconds, and a `ping` meanwhile must not wait for it.

mod tools;

use std::{
    io::{BufRead as _, Write as _},
    sync::{Arc, Mutex},
};

use molf_platform::Dirs;
use serde_json::{Value, json};

/// Newest first; what a client that asks for none of these is given.
pub const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// JSON-RPC's own codes.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Standard output, shared with the threads that answer `tools/call`: one
/// whole line at a time.
#[derive(Clone)]
struct Out(Arc<Mutex<std::io::Stdout>>);

impl Out {
    fn send(&self, message: &Value) {
        let mut out = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // A client that has gone away: nothing left to tell.
        let _ = writeln!(out, "{message}").and_then(|()| out.flush());
    }
}

struct Server {
    dirs: Dirs,
    /// What `initialize` settled on; the newest until then.
    version: Mutex<&'static str>,
}

/// Serves until standard input ends: the agent is gone.
pub fn run(dirs: Dirs) -> i32 {
    let server = Arc::new(Server { dirs, version: Mutex::new(VERSIONS[0]) });
    let out = Out(Arc::new(Mutex::new(std::io::stdout())));
    let mut calls = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(&line) {
            Err(_) => out.send(&error(Value::Null, PARSE_ERROR, "Parse error")),
            Ok(message) => {
                if let Some(call) = server.handle(message, &out) {
                    calls.push(call);
                }
            }
        }
        calls.retain(|call: &std::thread::JoinHandle<()>| !call.is_finished());
    }
    // A publish asked for just before the end is still answered.
    for call in calls {
        let _ = call.join();
    }
    0
}

fn result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

impl Server {
    /// One message; a thread when a call went to one.
    fn handle(self: &Arc<Self>, message: Value, out: &Out) -> Option<std::thread::JoinHandle<()>> {
        let Value::Object(message) = message else {
            // Batches left the protocol in 2025-06-18; a client of ours
            // sends none.
            out.send(&error(Value::Null, INVALID_REQUEST, "Invalid Request"));
            return None;
        };
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str);
        let (Some(method), Some(id)) = (method, id) else {
            // A notification — `notifications/initialized`, a cancel — or
            // an answer to a request of ours, which we never make: nothing
            // to say. A request without a method is the client's mistake.
            if method.is_none() && message.get("id").is_some_and(|id| !id.is_null()) && !is_answer(&message) {
                out.send(&error(message["id"].clone(), INVALID_REQUEST, "Invalid Request"));
            }
            return None;
        };
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            out.send(&error(id, INVALID_REQUEST, "Invalid Request"));
            return None;
        }
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => out.send(&result(id, self.initialize(&params))),
            "ping" => out.send(&result(id, json!({}))),
            "tools/list" => {
                let structured = self.structured();
                out.send(&result(id, json!({ "tools": tools::list(&self.dirs, structured) })));
            }
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                if !tools::exists(&name) {
                    out.send(&error(id, INVALID_PARAMS, &format!("Unknown tool: {name}")));
                    return None;
                }
                let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let (server, out) = (Arc::clone(self), out.clone());
                let spawned = std::thread::Builder::new().name("mcp-call".into()).spawn(move || {
                    let answer = tools::call(&server.dirs, &name, &arguments, server.structured());
                    out.send(&result(id, answer));
                });
                return spawned.ok();
            }
            _ => out.send(&error(id, METHOD_NOT_FOUND, &format!("Method not found: {method}"))),
        }
        None
    }

    fn initialize(&self, params: &Value) -> Value {
        let asked = params.get("protocolVersion").and_then(Value::as_str);
        let version = VERSIONS.iter().copied().find(|known| Some(*known) == asked).unwrap_or(VERSIONS[0]);
        *self.version.lock().unwrap() = version;
        json!({
            "protocolVersion": version,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": molf_agents::mcp::SERVER, "version": crate::BUILD },
            "instructions": crate::t!("mcp-instructions"),
        })
    }

    /// Whether results carry `structuredContent`, which came with
    /// 2025-06-18.
    fn structured(&self) -> bool {
        *self.version.lock().unwrap() >= "2025-06-18"
    }
}

/// `{"id", "result"}` or `{"id", "error"}`: a client answering us.
fn is_answer(message: &serde_json::Map<String, Value>) -> bool {
    message.contains_key("result") || message.contains_key("error")
}
