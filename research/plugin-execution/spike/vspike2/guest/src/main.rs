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
        } else if let Some(ms) = msg.strip_prefix("burn ") {
            // The plugin is honestly busy: it reads its mail, then burns CPU
            // in guest code, then comes back for more. Neither the epoch (it is
            // re-armed on every return from an import) nor a "has not read mail
            // for N seconds" watchdog sees anything wrong.
            let ms: u64 = ms.parse().unwrap();
            let t = std::time::Instant::now();
            let mut x: u64 = 0;
            while t.elapsed() < std::time::Duration::from_millis(ms) {
                for _ in 0..10_000 {
                    x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
                }
                std::hint::black_box(x);
            }
            host::send("burned");
        } else if msg == "bye" {
            println!("guest: exiting after {n} messages");
            return;
        } else {
            host::send(&format!("echo {msg}"));
        }
    }
}
