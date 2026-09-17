use wasi::http::types::{Fields, Method, OutgoingRequest, Scheme};
use wasi::http::outgoing_handler;

fn main() {
    let headers = Fields::new();
    let req = OutgoingRequest::new(headers);
    req.set_method(&Method::Get).unwrap();
    req.set_scheme(Some(&Scheme::Https)).unwrap();
    req.set_authority(Some("example.com")).unwrap();
    req.set_path_with_query(Some("/")).unwrap();
    let fut = outgoing_handler::handle(req, None).unwrap();
    fut.subscribe().block();
    let resp = fut.get().unwrap().unwrap().unwrap();
    let body = resp.consume().unwrap();
    let stream = body.stream().unwrap();
    let mut total = 0usize;
    loop {
        stream.subscribe().block();
        match stream.read(8192) {
            Ok(chunk) if chunk.is_empty() => continue,
            Ok(chunk) => total += chunk.len(),
            Err(_) => break,
        }
    }
    println!("{total}");
}
