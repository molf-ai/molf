//! A file for a session's program, put on that session's host (D364): the
//! chat's pictures (D361) and what is dropped on or pasted into a terminal
//! (D451) go this one way.
//!
//! In pieces with about a second of the link's pace in flight (D458): the
//! link may be 330 ms long and carry 50 KB a second up, and what is on its
//! way holds every keystroke and the chat of the connection behind it.
//! What comes back is the path the daemon gave the file there.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use futures::{StreamExt as _, channel::oneshot, stream::FuturesUnordered};
use gpui_kit::AsyncApp;
use molf_core::upload::{on_the_way, piece};
use molf_proto::{Call, CallError, CallResult, ErrorCode, SessionId, UPLOAD_MAX, Upload, WirePath};

use crate::gui::{shell, table::HostId};

/// Names an upload among this window's: the daemon tells a connection's
/// files apart by it, and the chat and the terminals share connections.
static SERIAL: AtomicU64 = AtomicU64::new(1);

/// `bytes`, called `name` where they came from, to `host` for `session`'s
/// program: the path they have there, or why not. `progress` hears how many
/// of the bytes the daemon has taken so far. Dropped before it is done, the
/// rest is not sent; the daemon removes the half it has with the connection.
pub async fn send(
    host: HostId,
    session: SessionId,
    name: String,
    bytes: Arc<Vec<u8>>,
    cx: &mut AsyncApp,
    mut progress: impl FnMut(u64, &mut AsyncApp),
) -> Result<WirePath, CallError> {
    // The daemon does not take an empty file (D364).
    if bytes.is_empty() {
        return Err(CallError::failed("an empty file"));
    }
    if bytes.len() as u64 > UPLOAD_MAX {
        return Err(CallError::new(ErrorCode::TooLarge));
    }
    let upload = SERIAL.fetch_add(1, Ordering::Relaxed);
    let size = bytes.len() as u64;
    let (mut next, mut answered) = (0, 0);
    let mut on_their_way = FuturesUnordered::new();
    let begun = Instant::now();
    loop {
        loop {
            let allowed = on_the_way(answered, begun.elapsed());
            if next >= bytes.len() || next as u64 - answered >= allowed as u64 {
                break;
            }
            let end = (next + piece(allowed)).min(bytes.len());
            let part = Upload {
                session,
                upload,
                name: name.clone(),
                size,
                offset: next as u64,
                bytes: bytes[next..end].to_vec(),
            };
            next = end;
            let (answer, answered_with) = oneshot::channel();
            cx.update(|cx| {
                shell::later(cx, move |shell, _| {
                    shell.request(host, Call::Upload(part), move |_, result, _| {
                        let _ = answer.send(result);
                    });
                })
            });
            on_their_way.push(async move { (end as u64, answered_with.await) });
        }
        // Every piece answered and no path: a daemon that took the last
        // piece as one more.
        let Some((end, answer)) = on_their_way.next().await else {
            tracing::warn!(upload, "the last piece answered without a path");
            return Err(CallError::failed("no path for the upload"));
        };
        match answer {
            Ok(CallResult::Ok) => {
                answered = answered.max(end);
                progress(answered, cx);
            }
            Ok(CallResult::Uploaded { path }) => {
                progress(size, cx);
                return Ok(path);
            }
            Ok(CallResult::Error(error)) => return Err(error),
            Ok(other) => {
                tracing::warn!(upload, "an upload answered with {other:?}");
                return Err(CallError::failed("an upload answered with something else"));
            }
            // The answer was dropped unsaid: the host left the window.
            Err(oneshot::Canceled) => return Err(CallError::failed("the host is gone")),
        }
    }
}
