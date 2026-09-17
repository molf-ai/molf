wit_bindgen::generate!({ path: "../../wit-sync2", world: "plug" });
use molf::acm::host;
struct Plug;
impl Guest for Plug {
    fn work(ms: u32) -> u64 { host::sleep(ms) }
    fn ping() -> u64 { 7 }
}
export!(Plug);
