wit_bindgen::generate!({ path: "../wit", world: "plugin" });

use crate::molf::plugin::hostops;
use crate::molf::plugin::types::Node;


struct P;

static mut COUNTER: u64 = 0;

impl Guest for P {
    fn render() -> Snapshot {
        let mut nodes = Vec::new();
        for i in 0..20 {
            nodes.push(Node { kind: "label".into(), text: format!("row {i}"), children: vec![] });
        }
        nodes.push(Node { kind: "stack".into(), text: String::new(), children: (0..20).collect() });
        let root = (nodes.len() - 1) as u32;
        Snapshot { nodes, root }
    }
    fn echo(s: String) -> String { s }
    fn bump() -> String {
        unsafe { COUNTER += 1; format!("counter={}", COUNTER) }
    }
    fn call_host(cmd: String) -> String {
        format!("op-{} for {cmd}", hostops::process_start(&cmd))
    }
    fn spin_forever() -> String {
        let mut x: u64 = 0;
        loop { x = std::hint::black_box(x).wrapping_add(1); }
    }
}
export!(P);
