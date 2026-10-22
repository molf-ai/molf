//! The one line `molf-server proxy` says before the pipe (D204): the only
//! thing a window reads across builds, so it is plain JSON on one line and
//! never changes shape.
//!
//! ```text
//! {"status":"ready"}
//! {"status":"build_mismatch","daemon":"a1b2c3d","proxy":"e4f5g6h","sessions":2}
//! {"status":"failed","log":"/home/u/.local/state/molf/daemon.log"}
//! {"status":"missing","platform":"Linux x86_64","path":"/home/u/.molf/server/e4f5g6h/molf-server"}
//! ```
//!
//! `missing` is not the proxy's: it is the shell's `printf` in the command a
//! window runs over `ssh` when no server of its build is there, so the type
//! has to read what that `printf` writes, not only what serde writes.
//!
//! Every field but `status` may be absent: a proxy of another build may know
//! fewer of them, and a window that reads `failed` without a log still says
//! that molf there could not start.

use serde::{Deserialize, Serialize};

/// What molf over there said first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ProxyStatus {
    /// The daemon of this build runs; the protocol follows on the stream.
    Ready,
    /// A daemon of another build runs there; the proxy left. `sessions` is
    /// counted by its processes, `None` where they could not be read (D223).
    BuildMismatch {
        #[serde(default)]
        daemon: String,
        #[serde(default)]
        proxy: String,
        #[serde(default)]
        sessions: Option<usize>,
        /// Its sessions have holders: replacing it ends none (holders.md).
        #[serde(default)]
        keeps: bool,
    },
    /// The daemon could not start; `log` is where it says why, there.
    Failed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log: Option<String>,
    },
    /// No `molf-server` of the build asked for there: what `uname -sm` says,
    /// and where the window's copy would go (D212).
    Missing {
        #[serde(default)]
        platform: String,
        #[serde(default)]
        path: String,
    },
    /// A status this build does not know.
    #[serde(other)]
    Unknown,
}

impl ProxyStatus {
    /// The line as the proxy writes it, without its newline.
    pub fn line(&self) -> String {
        serde_json::to_string(self).expect("a status always serialises")
    }

    /// The line as a window reads it, without its newline. A status line
    /// this build cannot read — a known status with a field of another
    /// type, as a proxy of another build might write — is `Unknown`, as an
    /// unknown status is: molf answered there, just not in words this
    /// build reads. Only a line that is no status at all is an error.
    pub fn parse(line: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(line).or_else(|error| {
            let value: serde_json::Value = serde_json::from_slice(line)?;
            if value.get("status").is_some_and(serde_json::Value::is_string) {
                Ok(ProxyStatus::Unknown)
            } else {
                Err(error)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_status_reads_back_as_written() {
        for status in [
            ProxyStatus::Ready,
            ProxyStatus::BuildMismatch { daemon: "a\"b".into(), proxy: "c\\d".into(), sessions: Some(2), keeps: false },
            ProxyStatus::BuildMismatch { daemon: "a".into(), proxy: "b".into(), sessions: None, keeps: false },
            ProxyStatus::Failed { log: Some("/home/u/.local/state/molf/daemon.log".into()) },
            ProxyStatus::Failed { log: None },
            ProxyStatus::Missing { platform: "Linux x86_64".into(), path: "/h/.molf/server/x/molf-server".into() },
        ] {
            assert_eq!(ProxyStatus::parse(status.line().as_bytes()).unwrap(), status);
        }
    }

    /// The forms written before this type, and by builds that know fewer
    /// fields, read the same.
    #[test]
    fn older_and_shorter_lines_are_read() {
        let mismatch = br#"{"status":"build_mismatch","daemon":"a1b2c3d","proxy":"e4f5g6h","sessions":null}"#;
        assert_eq!(
            ProxyStatus::parse(mismatch).unwrap(),
            ProxyStatus::BuildMismatch {
                daemon: "a1b2c3d".into(),
                proxy: "e4f5g6h".into(),
                sessions: None,
                keeps: false
            }
        );
        assert_eq!(ProxyStatus::parse(br#"{"status":"failed"}"#).unwrap(), ProxyStatus::Failed { log: None });
        assert_eq!(ProxyStatus::parse(br#"{"status":"sleeping"}"#).unwrap(), ProxyStatus::Unknown);
        assert!(ProxyStatus::parse(b"Welcome to devbox").is_err());
    }

    /// A known status with a field this build cannot read is a status all
    /// the same, one it does not understand; a line with no status is none.
    #[test]
    fn a_status_with_an_unreadable_field_is_unknown() {
        for line in [
            &br#"{"status":"build_mismatch","daemon":null,"proxy":"e4f5g6h"}"#[..],
            br#"{"status":"failed","log":5}"#,
            br#"{"status":"missing","platform":["Linux"],"path":"/h"}"#,
        ] {
            assert_eq!(ProxyStatus::parse(line).unwrap(), ProxyStatus::Unknown, "{}", String::from_utf8_lossy(line));
        }
        assert!(ProxyStatus::parse(br#"{"daemon":"a1b2c3d"}"#).is_err());
        assert!(ProxyStatus::parse(br#"{"status":7}"#).is_err());
    }
}
