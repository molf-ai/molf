// A plugin as a plain program, with the one thing the SDK is expected to do
// for supervision: answer the host's ping from inside `recv`, so that the
// author cannot forget to and cannot delay it by his own dispatch.
wit_bindgen::generate!({ path: "../wit", world: "plugin" });

use crate::molf::spike::host;

/// The SDK's recv: pings never reach the author's code.
fn sdk_recv() -> Result<String, String> {
    loop {
        let m = host::recv()?;
        if let Some(id) = m.strip_prefix("ping ") {
            host::send(&format!("pong {id}"));
            continue;
        }
        return Ok(m);
    }
}

fn burn(ms: u64) {
    let t = std::time::Instant::now();
    let mut x: u64 = 0;
    while t.elapsed() < std::time::Duration::from_millis(ms) {
        for _ in 0..10_000 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        }
        std::hint::black_box(x);
    }
}

fn main() {
    println!("guest: up");
    loop {
        let msg = match sdk_recv() {
            Ok(m) => m,
            Err(e) => {
                println!("guest: channel closed: {e}");
                return;
            }
        };
        if msg == "click" {
            host::send("clicked");
        } else if msg == "spin" {
            println!("guest: spinning forever");
            let mut x: u64 = 0;
            loop {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
                std::hint::black_box(x);
            }
        } else if let Some(ms) = msg.strip_prefix("burn ") {
            burn(ms.parse().unwrap());
            host::send("burned");
        } else if let Some(ms) = msg.strip_prefix("sleep ") {
            // A well-behaved plugin propagates the interrupt with `?` and goes
            // back to its loop; nothing is lost but the call.
            match host::blocking_sleep(ms.parse().unwrap()) {
                Ok(()) => host::send("slept"),
                Err(e) => host::send(&format!("interrupted: {e}")),
            }
        } else if let Some(ms) = msg.strip_prefix("stubborn ") {
            // A badly-behaved plugin retries the same call forever.
            let ms: u32 = ms.parse().unwrap();
            loop {
                if host::blocking_sleep(ms).is_ok() {
                    host::send("slept");
                    break;
                }
            }
        } else if let Some(mb) = msg.strip_prefix("alloc ") {
            let mb: usize = mb.parse().unwrap();
            let mut v: Vec<u8> = Vec::new();
            v.reserve_exact(mb << 20);
            v.resize(mb << 20, 7u8);
            std::hint::black_box(v.as_ptr());
            std::mem::forget(v);
            host::send(&format!("alloced {mb}"));
        } else if msg == "bye" {
            return;
        } else {
            host::send(&format!("echo {msg}"));
        }
    }
}
