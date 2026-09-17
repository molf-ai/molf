// Plain std::net from a wasip2 guest: does Rust std map onto wasi:sockets?
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Instant;

fn main() {
    let target = std::env::args().nth(1).unwrap_or_else(|| "example.com:80".into());
    let host = target.split(':').next().unwrap().to_string();

    let t0 = Instant::now();
    let addrs: Vec<_> = match target.to_socket_addrs() {
        Ok(a) => a.collect(),
        Err(e) => {
            println!("GUEST-ERR dns: {e}");
            std::process::exit(2);
        }
    };
    println!("GUEST dns ok in {:?}: {addrs:?}", t0.elapsed());

    let t1 = Instant::now();
    let mut s = match TcpStream::connect(&target) {
        Ok(s) => s,
        Err(e) => {
            println!("GUEST-ERR connect: {e}");
            std::process::exit(3);
        }
    };
    println!("GUEST connect ok in {:?}", t1.elapsed());

    let req = format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    if let Err(e) = s.write_all(req.as_bytes()) {
        println!("GUEST-ERR write: {e}");
        std::process::exit(4);
    }
    let mut buf = Vec::new();
    match s.read_to_end(&mut buf) {
        Ok(_) => {}
        Err(e) => {
            println!("GUEST-ERR read: {e}");
            std::process::exit(5);
        }
    }
    println!(
        "GUEST-OK bytes={} head={:?}",
        buf.len(),
        String::from_utf8_lossy(&buf[..buf.len().min(40)])
    );
}
