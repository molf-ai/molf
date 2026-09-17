wit_bindgen::generate!({ path: "../../wit-wait", world: "plug" });

use molf::wait::host;

struct Plug;

impl Guest for Plug {
    fn work(ms: u32) -> u64 {
        // The guest simply calls the import; whether it blocks is the host's
        // business, and the guest cannot tell the difference.
        host::sleep_blocking(ms)
    }
    fn ping() -> u64 {
        7
    }
    fn spin(rounds: u64) -> u64 {
        let mut acc = 0u64;
        for i in 0..rounds {
            acc = acc.wrapping_mul(6364136223846793005).wrapping_add(i);
        }
        acc
    }
    fn event_style(ms: u32) -> u64 {
        // Short import, no waiting inside the guest: the guest returns and is
        // re-entered later. Draining here only to keep the shape honest.
        let id = host::start(ms);
        if host::poll(id) { id } else { id }
    }
}

export!(Plug);
