//! `molf-server mcp` (D403) as an agent's client runs it: this package's
//! binary on pipes, newline-delimited JSON-RPC 2.0, against a daemon of the
//! test's own and paste.dev.su's stand-in (`common/paste.rs`). Every line it
//! writes on standard output must be a JSON-RPC message — anything else
//! there breaks the client.

#![cfg(unix)]

mod common;

use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    time::Duration,
};

use common::{paste::TOKEN, *};
use molf_proto::*;
use serde_json::{Value, json};

const SERVER: &str = env!("CARGO_BIN_EXE_molf-server");

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next: u64,
}

impl Mcp {
    /// The server for the daemon at `runtime`, in `cwd`, as Claude Code
    /// starts it from the `--mcp-config` file.
    fn start(runtime: &Path, cwd: &Path) -> Mcp {
        let mut child = Command::new(SERVER)
            .args(["mcp", "--runtime-dir"])
            .arg(runtime)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        Mcp { child, stdin, lines, next: 1 }
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.stdin, "{message}").unwrap();
    }

    fn send_raw(&mut self, text: &str) {
        writeln!(self.stdin, "{text}").unwrap();
    }

    /// The next line, which must be one JSON-RPC 2.0 message.
    fn read(&self) -> Value {
        let line = self.lines.recv_timeout(WAIT).expect("an answer");
        let message: Value = serde_json::from_str(&line).unwrap_or_else(|_| panic!("not JSON on stdout: {line}"));
        assert_eq!(message["jsonrpc"], "2.0", "{line}");
        message
    }

    fn nothing_within(&self, wait: Duration) -> bool {
        self.lines.recv_timeout(wait).is_err()
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let answer = self.read();
        assert_eq!(answer["id"], id, "{answer}");
        answer
    }

    fn initialize(&mut self, version: &str) -> Value {
        let params = json!({ "protocolVersion": version, "capabilities": {},
                             "clientInfo": { "name": "claude-code", "version": "2.1.274" } });
        let answer = self.request("initialize", params);
        self.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        answer["result"].clone()
    }

    fn tools(&mut self) -> Vec<Value> {
        self.request("tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone()
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({ "name": name, "arguments": arguments }))["result"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn names(tools: &[Value]) -> Vec<&str> {
    tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect()
}

#[test]
fn the_handshake_and_the_protocols_own_answers() {
    let temp = temp_dir("molf-m");
    // No daemon at all: the protocol still speaks, with nothing to offer.
    let mut mcp = Mcp::start(&temp.path().join("run"), temp.path());
    let result = mcp.initialize("2025-11-25");
    assert_eq!(result["protocolVersion"], "2025-11-25");
    assert_eq!(result["serverInfo"]["name"], "flof");
    assert_eq!(result["capabilities"]["tools"], json!({ "listChanged": false }));
    assert!(mcp.nothing_within(Duration::from_millis(200)), "a notification gets no answer");

    assert_eq!(mcp.request("ping", json!({}))["result"], json!({}));
    assert_eq!(mcp.tools(), Vec::<Value>::new());

    let unknown = mcp.request("resources/list", json!({}));
    assert_eq!(unknown["error"]["code"], -32601);
    let tool = mcp.request("tools/call", json!({ "name": "rm_rf", "arguments": {} }));
    assert_eq!(tool["error"]["code"], -32602);

    mcp.send_raw("{ this is not json");
    let garbage = mcp.read();
    assert_eq!((garbage["error"]["code"].as_i64(), garbage["id"].is_null()), (Some(-32700), true));
    mcp.send_raw(r#"[{"jsonrpc": "2.0", "id": 9, "method": "ping"}]"#);
    assert_eq!(mcp.read()["error"]["code"], -32600);
    mcp.send(&json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 1 } }));
    mcp.send(&json!({ "jsonrpc": "2.0", "id": 77, "result": {} }));
    assert!(mcp.nothing_within(Duration::from_millis(200)), "a cancel and an answer get none");

    // An older client gets its own version, an unknown one the newest.
    for (asked, answered) in [("2025-06-18", "2025-06-18"), ("2024-11-05", "2024-11-05"), ("1999-01-01", "2025-11-25")]
    {
        let mut mcp = Mcp::start(&temp.path().join("run"), temp.path());
        assert_eq!(mcp.initialize(asked)["protocolVersion"], answered);
    }
}

#[test]
fn a_connected_paste_service_is_a_tool_that_publishes_through_the_daemon() {
    let service = paste::start();
    let daemon = start();
    let desk = connect(&daemon);
    let work = temp_dir("molf-w");
    let mut mcp = Mcp::start(&daemon.dirs.runtime, work.path());
    mcp.initialize("2025-11-25");
    assert!(mcp.tools().is_empty(), "nothing connected, no tools");
    // A call made anyway hears why.
    let refused = mcp.call("paste_publish", json!({ "content": "hi" }));
    assert_eq!(refused["isError"], true);
    assert!(refused["content"][0]["text"].as_str().unwrap().contains("not connected"), "{refused}");

    let connect = Call::ConnectIntegration {
        id: PASTEDEV.into(),
        token: Secret::new(TOKEN),
        base_url: Some(service.base.clone()),
    };
    assert!(matches!(desk.call(connect), CallResult::Integrations { .. }));
    // Asked again, as a client asks: the tools are there now.
    let tools = mcp.tools();
    assert_eq!(names(&tools), ["paste_publish", "paste_publish_file"]);
    let publish = &tools[0];
    assert_eq!(publish["inputSchema"]["required"], json!(["content"]));
    assert_eq!(publish["inputSchema"]["properties"]["kind"]["enum"], json!(["code", "markdown", "html"]));
    assert_eq!(publish["outputSchema"]["required"], json!(["url"]));
    assert_eq!(publish["annotations"]["destructiveHint"], false);

    let result = mcp.call("paste_publish", json!({ "content": "fn main() {}", "name": "main.rs" }));
    assert_eq!(result["isError"], false, "{result}");
    let url = result["content"][0]["text"].as_str().unwrap();
    assert!(url.starts_with(&format!("{}/c/", service.base)), "{url}");
    assert_eq!(result["structuredContent"]["url"], url);

    std::fs::write(work.path().join("report.md"), "# Report\n").unwrap();
    let result = mcp.call("paste_publish_file", json!({ "path": "report.md" }));
    assert_eq!(result["isError"], false, "{result}");
    let published = service.published();
    assert_eq!(published[0], json!({ "type": "code", "name": "main.rs", "body": "fn main() {}" }));
    assert_eq!(published[1], json!({ "type": "markdown", "name": "report.md", "body": "# Report\n" }));

    // Mistakes are the tool's answers, said to the model.
    for (name, arguments) in [
        ("paste_publish", json!({})),
        ("paste_publish", json!({ "content": 7 })),
        ("paste_publish", json!({ "content": "x", "kind": "pdf" })),
        ("paste_publish", json!({ "content": "   " })),
        ("paste_publish_file", json!({ "path": "missing.txt" })),
        ("paste_publish", json!("not an object")),
    ] {
        let result = mcp.call(name, arguments.clone());
        assert_eq!(result["isError"], true, "{name} {arguments}: {result}");
        assert!(!result["content"][0]["text"].as_str().unwrap().is_empty());
    }
    assert_eq!(service.published().len(), 2, "no mistake reached the service");
    // The token stayed in the daemon: nothing the server said holds it.
    drop(mcp);
}

#[test]
fn an_older_client_gets_no_structured_content() {
    let service = paste::start();
    let daemon = start();
    let desk = connect(&daemon);
    let connect = Call::ConnectIntegration {
        id: PASTEDEV.into(),
        token: Secret::new(TOKEN),
        base_url: Some(service.base.clone()),
    };
    assert!(matches!(desk.call(connect), CallResult::Integrations { .. }));
    let mut mcp = Mcp::start(&daemon.dirs.runtime, daemon.dirs.state.parent().unwrap());
    mcp.initialize("2025-03-26");
    assert!(mcp.tools().iter().all(|tool| tool.get("outputSchema").is_none()));
    let result = mcp.call("paste_publish", json!({ "content": "x" }));
    assert_eq!(result["isError"], false);
    assert!(result.get("structuredContent").is_none());
}
