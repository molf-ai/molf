fn main() {
    // busy loop, never returns — imitates a runaway plugin
    let mut x: u64 = 0;
    loop { x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
           if x == 42 { println!("never"); } }
}
