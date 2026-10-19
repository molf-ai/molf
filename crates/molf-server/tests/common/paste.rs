//! A stand-in for paste.dev.su on this machine (D402): what its API
//! answers, for as long as the test holds it. The real service is never
//! asked by a test, and no test holds a real token.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
};

use serde_json::{Value, json};

/// The token the stand-in takes; any other is refused as the service
/// refuses one.
pub const TOKEN: &str = "pds_test_x";

/// One request as it came.
#[derive(Debug, Clone)]
pub struct Heard {
    pub method: String,
    pub path: String,
    pub authorization: Option<String>,
    pub body: String,
}

pub struct Paste {
    pub base: String,
    heard: Arc<Mutex<Vec<Heard>>>,
}

impl Paste {
    pub fn heard(&self) -> Vec<Heard> {
        self.heard.lock().unwrap().clone()
    }

    /// The snippets published, as the service got them.
    pub fn published(&self) -> Vec<Value> {
        self.heard()
            .into_iter()
            .filter(|heard| heard.method == "POST")
            .map(|heard| serde_json::from_str(&heard.body).unwrap())
            .collect()
    }
}

/// Listening until the process ends; a thread per connection.
pub fn start() -> Paste {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let heard = Arc::new(Mutex::new(Vec::new()));
    let (served, at) = (heard.clone(), base.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (heard, base) = (served.clone(), at.clone());
            std::thread::spawn(move || answer(stream, &heard, &base));
        }
    });
    Paste { base, heard }
}

fn answer(stream: std::net::TcpStream, heard: &Mutex<Vec<Heard>>, base: &str) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut first = String::new();
    if reader.read_line(&mut first).is_err() {
        return;
    }
    let mut parts = first.split_whitespace();
    let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let (mut length, mut authorization) = (0, None);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line.trim_end().is_empty() {
            break;
        }
        let (name, value) = line.trim_end().split_once(':').unwrap_or_default();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap_or(0),
            "authorization" => authorization = Some(value.trim().to_string()),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    let _ = reader.read_exact(&mut body);
    let body = String::from_utf8_lossy(&body).into_owned();
    let n = {
        let mut heard = heard.lock().unwrap();
        heard.push(Heard { method: method.clone(), path: path.clone(), authorization: authorization.clone(), body });
        heard.len()
    };
    let ours = authorization.as_deref() == Some(&format!("Bearer {TOKEN}"));
    let (status, reply) = match (method.as_str(), path.as_str(), ours) {
        (_, _, false) => {
            ("401 Unauthorized", json!({ "error": { "code": "unauthorized", "message": "invalid api key" } }))
        }
        ("GET", "/api/v1/auth/me", true) => ("200 OK", json!({ "id": "1", "username": "tester", "role": "user" })),
        ("POST", "/api/v1/snippets", true) => (
            "201 Created",
            json!({ "slug": format!("s{n}"), "url": format!("{base}/c/s{n}"), "raw_url": format!("{base}/c/s{n}/raw") }),
        ),
        _ => ("404 Not Found", json!({ "error": { "code": "not_found", "message": "no such route" } })),
    };
    let reply = reply.to_string();
    let mut stream = stream;
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    );
}
