// A plugin as a plain program: `fn main`, a loop, blocking calls, println.
wit_bindgen::generate!({ path: "../wit", world: "plugin" });

use crate::molf::spike::host;

fn main() {
    println!("guest: up");
    let mut n: u64 = 0;
    loop {
        let msg = match host::recv() {
            Ok(m) => m,
            Err(e) => {
                println!("guest: channel closed: {e}");
                return;
            }
        };
        n += 1;
        if msg == "ping" {
            host::send("pong");
        } else if msg == "spin" {
            println!("guest: spinning forever");
            let mut x: u64 = 0;
            loop {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
                std::hint::black_box(x);
            }
        } else if let Some(ms) = msg.strip_prefix("sleep ") {
            let ms: u32 = ms.parse().unwrap();
            match host::blocking_sleep(ms) {
                Ok(()) => host::send("slept"),
                Err(e) => {
                    println!("guest: sleep interrupted: {e}");
                    host::send("interrupted");
                }
            }
        } else if let Some(path) = msg.strip_prefix("write ") {
            std::fs::write(path, format!("messages seen: {n}")).unwrap();
            host::send("written");
        } else if msg == "bye" {
            println!("guest: exiting after {n} messages");
            return;
        } else {
            host::send(&format!("echo {msg}"));
        }
    }
}
