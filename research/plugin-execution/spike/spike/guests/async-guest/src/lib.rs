wit_bindgen::generate!({ path: "../../wit-async", world: "plug" });

use molf::acm::host;

struct Plug;

impl Guest for Plug {
    async fn work(ms: u32) -> u64 {
        host::sleep(ms).await
    }
    async fn work_then_done(ms: u32, tag: u32) -> u64 {
        let r = host::sleep(ms).await;
        host::done(tag);
        r
    }
    async fn ping() -> u64 {
        7
    }
    async fn p2_wait(ms: u64) -> u64 {
        // A WASI 0.2 pollable: `block` is an ordinary synchronous host import.
        let p = wasip2::clocks::monotonic_clock::subscribe_duration(ms * 1_000_000);
        p.block();
        ms
    }
    async fn spin(rounds: u64) -> u64 {
        let mut acc = 0u64;
        for i in 0..rounds {
            acc = acc.wrapping_mul(6364136223846793005).wrapping_add(i);
        }
        acc
    }
}

export!(Plug);
