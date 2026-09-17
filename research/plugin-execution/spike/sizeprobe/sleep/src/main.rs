fn main() {
    // blocks inside a HOST import (wasi:clocks poll) for 30s
    println!("sleep 1s");
    wasi::clocks::monotonic_clock::subscribe_duration(1_000_000_000).block();
    println!("woke up");
}
