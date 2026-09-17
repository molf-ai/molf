//! Probe guest: three shapes of waiting, nothing else.
wit_bindgen::generate!({ path: "../wit", world: "probe" });
use molf::waitprobe::host;

struct Probe;

impl Guest for Probe {
    fn handle(mode: u32, ms: u32) -> u32 {
        match mode {
            0 => host::sleep_blocking(ms),
            1 => host::sleep_async(ms),
            2 => spin(),
            3 => {
                // Wait in the host first, then run wasm again: if the epoch moved
                // while we were parked, the trap must land here and not earlier.
                let a = host::sleep_async(ms);
                a.wrapping_add(spin())
            }
            _ => 0,
        }
    }
}

fn spin() -> u32 {
    let mut n: u32 = 1;
    for _ in 0..3_000_000_000u64 {
        n = std::hint::black_box(n).wrapping_mul(3).wrapping_add(1);
    }
    n
}

export!(Probe);
