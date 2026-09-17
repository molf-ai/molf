wit_bindgen::generate!({
    path: "../../wit-proc",
    world: "proc",
    with: {
        "wasi:io/streams@0.2.12": wasip2::io::streams,
        "wasi:io/error@0.2.12": wasip2::io::error,
        "wasi:io/poll@0.2.12": wasip2::io::poll,
    },
});

use molf::proc::host;
use wasip2::io::streams::StreamError;

struct Plug;

impl Guest for Plug {
    fn drain(cmd: String) -> String {
        // The host hands over a live stream; the guest pulls chunk by chunk and
        // never sees a 1 MiB buffer limit.
        let stream = host::spawn(&cmd);
        let mut chunks = 0usize;
        let mut total = 0usize;
        let mut first = String::new();
        loop {
            match stream.blocking_read(4096) {
                Ok(b) => {
                    chunks += 1;
                    total += b.len();
                    if first.is_empty() {
                        first = String::from_utf8_lossy(&b[..b.len().min(24)]).into_owned();
                    }
                }
                Err(StreamError::Closed) => break,
                Err(StreamError::LastOperationFailed(e)) => {
                    return format!("ERR {}", e.to_debug_string());
                }
            }
        }
        format!("chunks={chunks} bytes={total} first={first:?}")
    }
}

export!(Plug);
