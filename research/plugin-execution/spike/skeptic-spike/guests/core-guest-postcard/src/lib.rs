//! Core-wasm guest: flat exports, own memory protocol, msgpack codec.
//! No component model, no WASI. Mirrors what Extism/Zellij/Lapce do.

use serde::Serialize;

#[derive(Serialize, Clone, Copy)]
enum Kind {
    Stack,
    Row,
    Text,
    Mono,
    Button,
    Field,
    Tabs,
    Items,
    Badge,
    Progress,
}

#[derive(Serialize)]
struct Node {
    kind: Kind,
    text: Option<String>,
    id: Option<String>,
    children: Vec<u32>,
}

#[derive(Serialize)]
struct Snapshot {
    nodes: Vec<Node>,
    root: u32,
}

fn leaf(kind: Kind, text: &str, id: Option<&str>) -> Node {
    Node {
        kind,
        text: Some(text.to_string()),
        id: id.map(|s| s.to_string()),
        children: Vec::new(),
    }
}

/// A 20-node panel roughly the shape of a real molf panel:
/// tabs, a filter field, a list of pull requests, a status row.
fn panel() -> Snapshot {
    let mut nodes: Vec<Node> = Vec::with_capacity(20);
    // 0: root stack
    nodes.push(Node { kind: Kind::Stack, text: None, id: None, children: vec![1, 5, 6, 18] });
    // 1: tabs with 3 children
    nodes.push(Node { kind: Kind::Tabs, text: None, id: Some("tabs".into()), children: vec![2, 3, 4] });
    nodes.push(leaf(Kind::Text, "To review", Some("tab-review")));
    nodes.push(leaf(Kind::Text, "Mine", Some("tab-mine")));
    nodes.push(leaf(Kind::Text, "All", Some("tab-all")));
    // 5: filter field
    nodes.push(leaf(Kind::Field, "filter", Some("filter")));
    // 6: list with 11 rows
    let row_ids: Vec<u32> = (7..18).collect();
    nodes.push(Node { kind: Kind::Items, text: None, id: Some("prs".into()), children: row_ids });
    for i in 0..11u32 {
        nodes.push(Node {
            kind: Kind::Row,
            text: Some(format!("#{} Fix the thing that broke in the daemon", 1200 + i)),
            id: Some(format!("pr-{}", 1200 + i)),
            children: Vec::new(),
        });
    }
    // 18: status row
    nodes.push(Node { kind: Kind::Badge, text: Some("rate limit 4931/5000".into()), id: None, children: vec![] });
    // 19: progress
    nodes.push(Node { kind: Kind::Progress, text: Some("47".into()), id: None, children: vec![] });
    Snapshot { nodes, root: 0 }
}

#[link(wasm_import_module = "env")]
extern "C" {
    /// Host import: bytes in, bytes out. The host allocates the answer inside
    /// guest memory through `alloc` and returns (ptr << 32 | len).
    fn http_request(ptr: u32, len: u32) -> u64;
}

#[no_mangle]
pub extern "C" fn alloc(len: u32) -> u32 {
    let mut buf = Vec::<u8>::with_capacity(len as usize);
    let ptr = buf.as_mut_ptr() as u32;
    core::mem::forget(buf);
    ptr
}

#[no_mangle]
pub unsafe extern "C" fn dealloc(ptr: u32, len: u32) {
    drop(Vec::from_raw_parts(ptr as *mut u8, 0, len as usize));
}

fn ship(bytes: Vec<u8>) -> u64 {
    let len = bytes.len() as u64;
    let ptr = bytes.as_ptr() as u64;
    core::mem::forget(bytes);
    (ptr << 32) | len
}

#[no_mangle]
pub extern "C" fn render() -> u64 {
    ship(postcard::to_allocvec(&panel()).unwrap())
}

#[no_mangle]
pub extern "C" fn fetch(ptr: u32, len: u32) -> u64 {
    let packed = unsafe { http_request(ptr, len) };
    // Answer already lives in our memory; hand it straight back so the host
    // can check the round trip end to end.
    packed
}
