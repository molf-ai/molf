use std::sync::Arc;

use molf_proto::{InputEvent, MirrorFrame, SessionId};

use crate::api::Core;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MirrorChunk {
    Snapshot { data: Vec<u8> },
    Output { data: Vec<u8> },
    Resize { cols: u16, rows: u16 },
}

impl From<MirrorFrame> for MirrorChunk {
    fn from(frame: MirrorFrame) -> Self {
        match frame {
            MirrorFrame::Snapshot { data } => Self::Snapshot { data },
            MirrorFrame::Output { data } => Self::Output { data },
            MirrorFrame::Resize { cols, rows } => Self::Resize { cols, rows },
        }
    }
}

#[uniffi::export(with_foreign)]
pub trait MirrorSink: Send + Sync {
    fn chunks(&self, chunks: Vec<MirrorChunk>);
}

#[uniffi::export]
impl Core {
    pub fn mirrorable(&self, host: String) -> bool {
        self.with_link_value(&host, |link| link.mirrorable()).unwrap_or(false)
    }

    pub fn mirror(&self, host: String, session: u64, sink: Arc<dyn MirrorSink>) {
        self.with_link(&host, |link| link.mirror(SessionId(session), sink));
    }

    pub fn unmirror(&self, host: String, session: u64) {
        self.with_link(&host, |link| link.unmirror(SessionId(session)));
    }

    pub fn mirror_write(&self, host: String, session: u64, data: Vec<u8>) {
        self.with_link(&host, |link| link.input(SessionId(session), InputEvent::Bytes { data }));
    }

    pub fn mirror_resize(&self, host: String, session: u64, cols: u16, rows: u16) {
        self.with_link(&host, |link| link.mirror_resize(SessionId(session), cols, rows));
    }
}
