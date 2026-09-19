use serde::{Deserialize, Serialize};
use std::{
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PathBytes(pub Vec<u8>);
impl PathBytes {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self(path.as_ref().as_os_str().as_bytes().to_vec())
    }
    pub fn path(&self) -> PathBuf {
        std::ffi::OsString::from_vec(self.0.clone()).into()
    }
    pub fn label(&self) -> String {
        self.path().to_string_lossy().into_owned()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fault {
    Missing,
    Denied,
    OutsideRoot,
    Unsupported,
    InvalidEncoding,
    Binary,
    Changed,
    Io,
}
impl From<std::io::Error> for Fault {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => Self::Missing,
            std::io::ErrorKind::PermissionDenied => Self::Denied,
            _ => Self::Io,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub path: PathBytes,
    pub name: String,
    pub directory: bool,
    pub symlink: bool,
    pub accessible: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub revision: u64,
    pub next: Option<usize>,
    pub total: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub text: String,
    pub revision: u64,
    pub bytes: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Operation {
    TerminalStart,
    TerminalKey {
        key: String,
        text: String,
        modifiers: u16,
        action: u32,
    },
    TerminalResize {
        cols: u16,
        rows: u16,
    },
    TerminalScroll {
        rows: i32,
    },
    List {
        path: PathBytes,
        offset: usize,
        revision: Option<u64>,
        page_size: usize,
    },
    Read {
        path: PathBytes,
    },
    Watch {
        path: PathBytes,
        owner: u64,
    },
    Unwatch {
        owner: u64,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub generation: u64,
    pub root: PathBytes,
    pub operation: Operation,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Payload {
    Page(Page),
    Document(Document),
    Watching,
    Error(Fault),
}
pub type TerminalRows = Vec<Vec<(String, Option<u32>, Option<u32>)>>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Response {
    TerminalFrame {
        rows: TerminalRows,
        fg: u32,
        bg: u32,
        cursor: Option<(u16, u16)>,
    },
    Reply {
        id: u64,
        generation: u64,
        payload: Payload,
    },
    Invalidated {
        owners: Vec<u64>,
        coverage_lost: bool,
    },
}
