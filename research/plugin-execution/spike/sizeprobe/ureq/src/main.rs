fn main() {
    let body = ureq::get("https://example.com").call().unwrap().into_body().read_to_string().unwrap();
    println!("{}", body.len());
}
