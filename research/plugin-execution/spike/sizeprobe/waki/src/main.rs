use waki::Client;
fn main() {
    let resp = Client::new()
        .get("https://example.com")
        .headers([("user-agent", "molf-probe")])
        .connect_timeout(std::time::Duration::from_secs(5))
        .send()
        .unwrap();
    println!("status={} bytes={}", resp.status_code(), resp.body().unwrap().len());
}
