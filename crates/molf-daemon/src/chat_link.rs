//! Where Claude Code's plugin talks to the daemon (D200): small HTTP requests
//! over a Unix socket, because that is what a plugin can make
//! (`$.http.fetch` with `socketPath`) — it cannot listen, so what the daemon
//! has for it waits for its next long poll.
//!
//! One thread per request: two of them — a permission request and a poll —
//! hold their connection open for up to [`HOLD`], and a plugin has both
//! open most of the time. Requests are few otherwise, and short.
//!
//! **Trust.** As for the hooks socket: the runtime directory is the user's
//! alone, so whoever connects runs as the user. The request names its
//! session, process and run; a stale one changes nothing.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use molf_proto::SessionId;
use serde_json::Value;

use crate::{
    chat::{Report, Reported},
    entry::Entry,
    hub::Hub,
};

/// How long a permission request or a poll is held before the plugin is
/// told to ask again. Well under any deadline the engine or its HTTP stack
/// might have, and long enough that asking again costs nothing.
pub const HOLD: Duration = Duration::from_secs(25);
/// A request that does not arrive whole in this long is dropped.
const READ_DEADLINE: Duration = Duration::from_secs(10);
/// A resumed conversation's history is the largest request there is.
const LARGEST: usize = 32 << 20;
const COMMANDS: usize = 1000;

pub struct ChatListener {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
}

impl Drop for ChatListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // The accept loop wakes for a connection; this one only says stop.
        let _ = UnixStream::connect(&self.socket);
        let _ = std::fs::remove_file(&self.socket);
    }
}

pub fn listen(hub: &Arc<Hub>) -> std::io::Result<ChatListener> {
    let socket = hub.dirs.chat_socket();
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    std::fs::set_permissions(&socket, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    let stop = Arc::new(AtomicBool::new(false));
    let (hub, stopping) = (Arc::downgrade(hub), stop.clone());
    std::thread::Builder::new().name("chat-accept".into()).spawn(move || accept(listener, hub, stopping))?;
    Ok(ChatListener { socket, stop })
}

fn accept(listener: UnixListener, hub: Weak<Hub>, stop: Arc<AtomicBool>) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Acquire) {
            return;
        }
        let Ok(stream) = stream else { continue };
        let hub = hub.clone();
        let spawned = std::thread::Builder::new().name("chat".into()).spawn(move || {
            if let Some(hub) = hub.upgrade() {
                serve(&hub, stream);
            }
        });
        if let Err(error) = spawned {
            tracing::warn!("chat request dropped: {error}");
        }
    }
}

fn serve(hub: &Arc<Hub>, stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(READ_DEADLINE));
    let mut reader = BufReader::new(&stream);
    let Some((route, body)) = read_request(&mut reader) else { return };
    let answer = handle(hub, &route, &body);
    let mut stream = &stream;
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    );
}

/// The route (the path without its slash) and the body of one request.
fn read_request(reader: &mut impl BufRead) -> Option<(String, Vec<u8>)> {
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let route = line.split_whitespace().nth(1)?.trim_start_matches('/').to_string();
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).ok()?;
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok()?;
        }
    }
    if length > LARGEST {
        tracing::warn!(target: "molf_daemon::chat", "a chat request of {length} bytes was dropped");
        return None;
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some((route, body))
}

/// The answer to one request: what the plugin reads. Empty for everything
/// but a permission request and a poll.
fn handle(hub: &Arc<Hub>, route: &str, body: &[u8]) -> String {
    let Ok(body) = serde_json::from_slice::<Value>(body) else { return String::new() };
    let field = |name: &str| body.get(name).and_then(Value::as_str);
    let (Some(session), Some(incarnation), Some(run)) =
        (body.get("session").and_then(Value::as_u64), body.get("incarnation").and_then(Value::as_u64), field("run"))
    else {
        return String::new();
    };
    // What a stale request gets: a permission request goes back to the
    // terminal, where the person can still answer it.
    let stale = if route == "ask" { "ask" } else { "" };
    let Ok(entry) = hub.find(SessionId(session)) else { return stale.into() };
    if entry.incarnation() as u64 != incarnation {
        return stale.into();
    }
    let items = |name: &str| -> Vec<Reported> {
        body.get(name)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect()
    };
    let report = match route {
        "start" => Report::Start { model: field("model").map(str::to_string), items: items("items") },
        "items" => Report::Items(items("items")),
        "delta" => Report::Delta(field("text").unwrap_or_default().to_string()),
        "turn" => Report::Turn,
        "status" => {
            Report::Status { model: field("model").map(str::to_string), mode: field("mode").map(str::to_string) }
        }
        "commands" => Report::Commands(
            body.get("commands")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(COMMANDS)
                .filter_map(|command| {
                    let name = command.get("name")?.as_str()?;
                    let description = command.get("description").and_then(Value::as_str).unwrap_or_default();
                    Some(molf_proto::ChatCommandInfo {
                        name: name.chars().take(64).collect(),
                        description: description.chars().take(160).collect(),
                    })
                })
                .collect(),
        ),
        "end" => Report::End,
        "ask" => {
            let (Some(id), Some(tool)) = (field("id"), field("tool")) else { return "ask".into() };
            return ask(hub, &entry, run, id, tool, body.get("input").unwrap_or(&Value::Null)).into();
        }
        "poll" => return poll(&entry, run),
        _ => return String::new(),
    };
    let connects = matches!(report, Report::Start { .. } | Report::End);
    let changed = entry.chat.lock().unwrap().report(run, report);
    entry.chat_wake.notify_all();
    if changed {
        hub.chat_publish(&entry);
    }
    if connects {
        // Whether the session can be shown as a chat is part of the list.
        hub.session_changed(&entry);
    }
    String::new()
}

/// Waits for the person's answer while some window shows the chat; while
/// none does, the terminal asks (D200).
fn ask(hub: &Hub, entry: &Entry, run: &str, id: &str, tool: &str, input: &Value) -> &'static str {
    let shown = {
        let mut chat = entry.chat.lock().unwrap();
        if !chat.is_run(run) || !chat.has_viewers() {
            return "ask";
        }
        chat.ask(id, tool, input)
    };
    if shown {
        hub.chat_publish(entry);
        hub.chat_asked(entry, tool);
    }
    let deadline = Instant::now() + HOLD;
    let mut chat = entry.chat.lock().unwrap();
    loop {
        if let Some(allow) = chat.take_answer(id) {
            drop(chat);
            hub.chat_publish(entry);
            hub.chat_answered(entry);
            return if allow { "allow" } else { "deny" };
        }
        // Nobody to answer here any more, or the question is gone with its
        // turn: back to the terminal.
        if !chat.is_run(run) || !chat.has_viewers() || !chat.is_asking(id) {
            let dropped = chat.drop_ask(id);
            drop(chat);
            if dropped {
                hub.chat_publish(entry);
            }
            return "ask";
        }
        let now = Instant::now();
        if now >= deadline {
            return "wait";
        }
        chat = entry.chat_wake.wait_timeout(chat, deadline - now).unwrap().0;
    }
}

/// The next order for the plugin, or nothing within [`HOLD`].
fn poll(entry: &Entry, run: &str) -> String {
    let deadline = Instant::now() + HOLD;
    let mut chat = entry.chat.lock().unwrap();
    loop {
        if !chat.is_run(run) {
            return String::new();
        }
        if let Some(order) = chat.next_order() {
            return order.to_json();
        }
        let now = Instant::now();
        if now >= deadline {
            return String::new();
        }
        chat = entry.chat_wake.wait_timeout(chat, deadline - now).unwrap().0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_its_route_and_its_body() {
        let raw = b"POST /items HTTP/1.1\r\nhost: molf\r\nContent-Length: 4\r\n\r\n{\"a\"";
        assert_eq!(read_request(&mut &raw[..]), Some(("items".to_string(), b"{\"a\"".to_vec())));
    }

    #[test]
    fn a_body_shorter_than_it_says_is_no_request() {
        let raw = b"POST /items HTTP/1.1\r\ncontent-length: 10\r\n\r\n{}";
        assert_eq!(read_request(&mut &raw[..]), None);
    }
}
