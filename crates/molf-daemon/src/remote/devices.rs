//! `remote/devices.json`: the paired phones (MB4). Written by the same kind
//! of background writer as the state file (DM12), and read once at start.

use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use molf_platform::persist::{self, Loaded, Versioned, Writer};
use molf_proto::DeviceInfo;
use molf_tls::Fingerprint;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DevicesFile {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub devices: Vec<DeviceRecord>,
}

impl Versioned for DevicesFile {
    const VERSION: u32 = 1;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceRecord {
    /// 64 hex digits; the device's identity (D126).
    pub fingerprint: String,
    pub name: String,
    pub paired_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<u64>,
}

impl DeviceRecord {
    pub fn info(&self) -> DeviceInfo {
        DeviceInfo {
            fingerprint: self.fingerprint.clone(),
            name: self.name.clone(),
            paired_at: self.paired_at,
            last_seen: self.last_seen,
            connected: false,
        }
    }

    pub fn fingerprint(&self) -> Option<Fingerprint> {
        Fingerprint::parse(&self.fingerprint)
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The list and its writer. `writer` is `None` when the file could be
/// neither read nor set aside: then the list stays empty and nothing is
/// written, as with the state file (ST8).
pub struct Devices {
    pub records: Vec<DeviceRecord>,
    writer: Option<Writer>,
}

impl Devices {
    pub fn load(path: &Path) -> Self {
        let (records, writer) = match persist::load::<DevicesFile>(path) {
            Loaded::Ok(document, clearance) => (document.devices, Some(Writer::start(clearance))),
            Loaded::Absent(clearance) => (Vec::new(), Some(Writer::start(clearance))),
            Loaded::SetAside { kept_as, reason, clearance } => {
                tracing::warn!("devices file unusable ({reason}); kept as {}", kept_as.display());
                (Vec::new(), Some(Writer::start(clearance)))
            }
            Loaded::Kept { reason } => {
                tracing::warn!("devices file {} unusable ({reason}); left in place, nothing is saved", path.display());
                (Vec::new(), None)
            }
        };
        // A record whose fingerprint does not parse can never connect and
        // is dropped here rather than carried for ever.
        let records = records.into_iter().filter(|r| r.fingerprint().is_some()).collect();
        Self { records, writer }
    }

    pub fn find(&self, fingerprint: &Fingerprint) -> Option<&DeviceRecord> {
        self.records.iter().find(|r| r.fingerprint() == Some(*fingerprint))
    }

    pub fn find_mut(&mut self, fingerprint: &Fingerprint) -> Option<&mut DeviceRecord> {
        self.records.iter_mut().find(|r| r.fingerprint() == Some(*fingerprint))
    }

    pub fn save(&self) {
        if let Some(writer) = &self.writer {
            writer.save(&DevicesFile { version: DevicesFile::VERSION, devices: self.records.clone() });
        }
    }

    pub fn flush(&self) {
        if let Some(writer) = &self.writer {
            writer.flush();
        }
    }
}
