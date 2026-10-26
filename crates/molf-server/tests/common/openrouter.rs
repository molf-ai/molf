//! A stand-in for OpenRouter's key check on this machine (D459): `GET
//! /v1/key` under the base, as `https://openrouter.ai/api` answers it. The
//! real service is never asked by a test, and no test holds a real key.

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
};

use serde_json::json;

/// The key the stand-in takes; any other is refused as OpenRouter refuses
/// one.
pub const KEY: &str = "sk-or-v1-test-key";

/// The label it gives the key.
pub const LABEL: &str = "flof test";

/// One request: its path and its `Authorization`.
pub type Heard = (String, Option<String>);

pub struct OpenRouter {
    pub base: String,
    heard: Arc<Mutex<Vec<Heard>>>,
}

impl OpenRouter {
    pub fn heard(&self) -> Vec<Heard> {
        self.heard.lock().unwrap().clone()
    }
}

/// Listening until the process ends; a thread per connection.
pub fn start() -> OpenRouter {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let heard = Arc::new(Mutex::new(Vec::new()));
    let served = heard.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let heard = served.clone();
            std::thread::spawn(move || answer(stream, &heard));
        }
    });
    OpenRouter { base, heard }
}

fn answer(stream: std::net::TcpStream, heard: &Mutex<Vec<Heard>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut first = String::new();
    if reader.read_line(&mut first).is_err() {
        return;
    }
    let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
    let mut authorization = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line.trim_end().is_empty() {
            break;
        }
        if let Some((name, value)) = line.trim_end().split_once(':')
            && name.eq_ignore_ascii_case("authorization")
        {
            authorization = Some(value.trim().to_string());
        }
    }
    heard.lock().unwrap().push((path.clone(), authorization.clone()));
    let ours = authorization.as_deref() == Some(&format!("Bearer {KEY}"));
    let (status, reply) = match (path.as_str(), ours) {
        ("/api/v1/key", true) => ("200 OK", json!({ "data": { "label": LABEL, "limit": null, "usage": 0 } })),
        (_, false) => ("401 Unauthorized", json!({ "error": { "code": 401, "message": "No auth credentials found" } })),
        _ => ("404 Not Found", json!({ "error": { "code": 404, "message": "Not Found" } })),
    };
    let reply = reply.to_string();
    let mut stream = stream;
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    );
}
