use wstd::http::{Body, Client, Request};

#[wstd::main]
async fn main() {
    let url = std::env::args().nth(1).unwrap_or_else(|| "https://example.com/".into());
    let req = Request::get(&url).body(Body::empty()).unwrap();
    match Client::new().send(req).await {
        Ok(mut resp) => {
            let status = resp.status();
            let body = resp.body_mut().bytes_contents().await.unwrap_or_default();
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
