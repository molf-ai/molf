wit_bindgen::generate!({ path: "../wit", world: "plugin" });
use crate::molf::spike::host;

fn main() {
    println!("guest: up");
    host::send_req(&host::Request::Beta("hello".into()));
    match host::recv_ev() {
        host::Event::One => println!("guest: got One"),
        host::Event::Two(s) => println!("guest: got Two({s})"),
    }
    println!("guest: done");
}
