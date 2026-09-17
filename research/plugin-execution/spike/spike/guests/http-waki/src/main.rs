fn main() {
    let url = std::env::args().nth(1).unwrap_or_else(|| "https://example.com/".into());
    match waki::Client::new().get(&url).send() {
        Ok(resp) => {
            let status = resp.status_code();
            let body = resp.body().unwrap_or_default();
            println!(
                "GUEST-OK status={status} body_bytes={} head={:?}",
                body.len(),
                String::from_utf8_lossy(&body[..body.len().min(48)])
            );
        }
        Err(e) => {
            println!("GUEST-ERR {e:?}");
            std::process::exit(2);
        }
    }
}
