//! The pairing link the QR carries (MB4):
//! `molf://pair?addr=<ip:port>&addr=…&node=<iroh id>&fp=<fingerprint>&secret=<32 hex>&name=<host>`.
//! The addresses are the ones the daemon listens on right now, the node its
//! iroh endpoint, the path from any network (D176); either may be absent,
//! not both. The secret lives five minutes and works once.

use std::{fmt, net::SocketAddr};

use crate::Fingerprint;

pub const SCHEME: &str = "molf://pair?";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingLink {
    pub addrs: Vec<SocketAddr>,
    pub node: Option<String>,
    pub fingerprint: Fingerprint,
    pub secret: String,
    pub name: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LinkError {
    NotAPairingLink,
    /// A parameter is missing or malformed; named.
    Bad(&'static str),
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LinkError::NotAPairingLink => f.write_str("not a molf pairing link"),
            LinkError::Bad(what) => write!(f, "bad or missing {what}"),
        }
    }
}

impl std::error::Error for LinkError {}

impl PairingLink {
    pub fn parse(text: &str) -> Result<Self, LinkError> {
        let query = text.trim().strip_prefix(SCHEME).ok_or(LinkError::NotAPairingLink)?;
        let (mut addrs, mut node, mut fingerprint, mut secret, mut name) = (Vec::new(), None, None, None, None);
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            let (key, value) = pair.split_once('=').ok_or(LinkError::Bad("parameter"))?;
            match key {
                "addr" => addrs.push(value.parse().map_err(|_| LinkError::Bad("addr"))?),
                "node" if !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                    node = Some(value.to_string())
                }
                "node" => return Err(LinkError::Bad("node")),
                "fp" => fingerprint = Some(Fingerprint::parse(value).ok_or(LinkError::Bad("fp"))?),
                "secret" => {
                    if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(LinkError::Bad("secret"));
                    }
                    secret = Some(value.to_ascii_lowercase());
                }
                "name" => name = Some(decode(value).ok_or(LinkError::Bad("name"))?),
                _ => {}
            }
        }
        if addrs.is_empty() && node.is_none() {
            return Err(LinkError::Bad("addr"));
        }
        Ok(Self {
            addrs,
            node,
            fingerprint: fingerprint.ok_or(LinkError::Bad("fp"))?,
            secret: secret.ok_or(LinkError::Bad("secret"))?,
            name: name.unwrap_or_default(),
        })
    }
}

impl fmt::Display for PairingLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(SCHEME)?;
        for addr in &self.addrs {
            write!(f, "addr={addr}&")?;
        }
        if let Some(node) = &self.node {
            write!(f, "node={node}&")?;
        }
        write!(f, "fp={}&secret={}&name={}", self.fingerprint, self.secret, encode(&self.name))
    }
}

/// Percent-encoding of everything but the unreserved characters, so a
/// host name with a space or a non-ASCII letter survives a query string.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let pair = bytes.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}
