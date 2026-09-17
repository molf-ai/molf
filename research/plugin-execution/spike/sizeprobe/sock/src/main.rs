use std::io::{Read, Write};
use std::net::TcpStream;
fn main() {
    let mut s = TcpStream::connect("example.com:80").unwrap();
    s.write_all(b"GET / HTTP/1.0\r\nHost: example.com\r\n\r\n").unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).unwrap();
    println!("{}", buf.len());
}
