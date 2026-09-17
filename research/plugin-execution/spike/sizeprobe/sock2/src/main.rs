use std::io::Read;
use std::net::TcpStream;
fn main() {
    println!("connecting with std::net from inside wasm");
    let mut s = TcpStream::connect("127.0.0.1:18081").unwrap();
    println!("connected; blocking read that never returns");
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).unwrap();   // server never sends
    println!("read {n}");
}
