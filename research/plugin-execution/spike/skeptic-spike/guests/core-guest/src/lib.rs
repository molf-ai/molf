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
    /// Hand-rolled stream: the host fills our buffer and says how many bytes.
    /// Zero means end of stream. This is what B has to write instead of
    /// `wasi:io/streams`.
    fn stream_read(handle: u32, ptr: u32, len: u32) -> u32;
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
    ship(rmp_serde::to_vec(&panel()).unwrap())
}

#[no_mangle]
pub extern "C" fn fetch(ptr: u32, len: u32) -> u64 {
    let packed = unsafe { http_request(ptr, len) };
    // Answer already lives in our memory; hand it straight back so the host
    // can check the round trip end to end.
    packed
}

/// Pull a whole stream through the hand-rolled import, counting lines the way
/// a log panel would. Returns (bytes << 32 | lines).
#[no_mangle]
pub extern "C" fn drain(handle: u32, chunk: u32) -> u64 {
    let mut buf = vec![0u8; chunk as usize];
    let mut total: u64 = 0;
    let mut lines: u64 = 0;
    loop {
        let n = unsafe { stream_read(handle, buf.as_mut_ptr() as u32, chunk) };
        if n == 0 {
            break;
        }
        total += n as u64;
        lines += buf[..n as usize].iter().filter(|b| **b == b'\n').count() as u64;
    }
    (total << 32) | (lines & 0xffff_ffff)
}

/// A counting loop with no way out — the fixture for "epochs interrupt a hung
/// guest", to check that supervision is a core-wasm feature, not a component one.
#[no_mangle]
pub extern "C" fn spin() -> u64 {
    let mut i: u64 = 0;
    loop {
        i = i.wrapping_add(1);
        core::hint::black_box(i);
    }
}

/// Grow the heap until the host's limiter says no.
#[no_mangle]
pub extern "C" fn grow(mb: u32) -> u64 {
    let mut kept: Vec<Vec<u8>> = Vec::new();
    for _ in 0..mb {
        let mut v = vec![0u8; 1024 * 1024];
        v[0] = 1;
        kept.push(v);
    }
    kept.len() as u64
}
