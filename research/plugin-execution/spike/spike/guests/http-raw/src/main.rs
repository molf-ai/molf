// Raw wasi:http/outgoing-handler from the guest. No wrapper crate, no TLS in
// the guest: the scheme is https and the host is expected to terminate TLS.
use wasip2::http::outgoing_handler;
use wasip2::http::types::{Fields, Method, OutgoingRequest, RequestOptions, Scheme};
use wasip2::io::streams::StreamError;

fn main() {
    let url = std::env::args().nth(1).unwrap_or_else(|| "https://example.com/".into());
    let (scheme, rest) = match url.split_once("://") {
        Some(("https", r)) => (Scheme::Https, r),
        Some(("http", r)) => (Scheme::Http, r),
        _ => panic!("bad url"),
    };
    let (authority, path) = match rest.split_once('/') {
        Some((a, p)) => (a.to_string(), format!("/{p}")),
        None => (rest.to_string(), "/".to_string()),
    };

    let req = OutgoingRequest::new(Fields::new());
    req.set_method(&Method::Get).unwrap();
    req.set_scheme(Some(&scheme)).unwrap();
    req.set_authority(Some(&authority)).unwrap();
    req.set_path_with_query(Some(&path)).unwrap();

    // Optional second argument: connect timeout in ms, set by the guest.
    let opts = std::env::args().nth(2).and_then(|v| v.parse::<u64>().ok()).map(|ms| {
        let o = RequestOptions::new();
        o.set_connect_timeout(Some(ms * 1_000_000)).unwrap();
        o.set_first_byte_timeout(Some(ms * 1_000_000)).unwrap();
        o
    });
    let started = std::time::Instant::now();
    let future = match outgoing_handler::handle(req, opts) {
        Ok(f) => f,
        Err(e) => {
            println!("GUEST-ERR handle: {e:?}");
            std::process::exit(2);
        }
    };
    // Blocking wait on the host-side pollable: the guest stack is inside one
    // call and the host decides how to suspend it.
    future.subscribe().block();
    let resp = match future.get().expect("ready").expect("not taken") {
        Ok(r) => r,
        Err(e) => {
            println!("GUEST-ERR response after {:?}: {e:?}", started.elapsed());
            std::process::exit(3);
        }
    };
    let status = resp.status();
    let hdrs = resp.headers().entries().len();
    let body = resp.consume().unwrap();
    let stream = body.stream().unwrap();
    let mut total = 0usize;
    let mut head = Vec::new();
    loop {
        match stream.blocking_read(8192) {
            Ok(chunk) => {
                total += chunk.len();
                if head.len() < 64 {
                    head.extend_from_slice(&chunk[..chunk.len().min(64)]);
                }
            }
            Err(StreamError::Closed) => break,
            Err(StreamError::LastOperationFailed(e)) => {
                println!("GUEST-ERR stream: {}", e.to_debug_string());
                std::process::exit(4);
            }
        }
    }
    println!(
        "GUEST-OK status={status} headers={hdrs} body_bytes={total} head={:?}",
        String::from_utf8_lossy(&head[..head.len().min(48)])
    );
}
