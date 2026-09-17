use extism_pdk::*;
use serde::Serialize;

// A panel described as data, the way molf plugins would do it:
// a flat arena of nodes returned as JSON.
#[derive(Serialize)]
struct Node { kind: String, text: String, children: Vec<u32> }
#[derive(Serialize)]
struct Snapshot { nodes: Vec<Node>, root: u32 }

#[host_fn]
extern "ExtismHost" {
    // a molf-style host import: start a process, get an operation id back
    fn process_start(cmd: String) -> String;
}

#[plugin_fn]
pub fn render(_input: ()) -> FnResult<Json<Snapshot>> {
    let mut nodes = Vec::new();
    for i in 0..20 {
        nodes.push(Node { kind: "label".into(), text: format!("row {i}"), children: vec![] });
    }
    let children: Vec<u32> = (0..20).collect();
    nodes.push(Node { kind: "stack".into(), text: String::new(), children });
    let root = (nodes.len() - 1) as u32;
    Ok(Json(Snapshot { nodes, root }))
}

#[plugin_fn]
pub fn echo(input: String) -> FnResult<String> {
    Ok(input)
}

#[plugin_fn]
pub fn call_host(input: String) -> FnResult<String> {
    let out = unsafe { process_start(input)? };
    Ok(out)
}

#[plugin_fn]
pub fn fetch(url: String) -> FnResult<String> {
    let req = HttpRequest::new(&url).with_method("GET");
    let res = http::request::<()>(&req, None)?;
    Ok(format!("status={} bytes={}", res.status_code(), res.body().len()))
}

static mut SINK: u64 = 0;

#[plugin_fn]
pub fn spin_forever(_input: ()) -> FnResult<String> {
    let mut x: u64 = 0;
    loop {
        x = std::hint::black_box(x).wrapping_add(1);
        unsafe { std::ptr::write_volatile(std::ptr::addr_of_mut!(SINK), x) };
    }
}

// A guest that tries to WAIT: sleeps via WASI clock. Does the host time it out?
#[plugin_fn]
pub fn sleep_in_guest(ms: String) -> FnResult<String> {
    let ms: u64 = ms.parse().unwrap_or(3000);
    std::thread::sleep(std::time::Duration::from_millis(ms));
    Ok(format!("slept {ms}"))
}

// A guest blocked inside a HOST call (http). Does the timeout reach it?
#[plugin_fn]
pub fn slow_http(url: String) -> FnResult<String> {
    let req = HttpRequest::new(&url).with_method("GET");
    let res = http::request::<()>(&req, None)?;
    Ok(format!("status={}", res.status_code()))
}

#[plugin_fn]
pub fn read_config(key: String) -> FnResult<String> {
    Ok(config::get(&key)?.unwrap_or_else(|| "<none>".into()))
}

#[plugin_fn]
pub fn touch_file(path: String) -> FnResult<String> {
    std::fs::write(&path, b"hello from guest")?;
    let back = std::fs::read_to_string(&path)?;
    Ok(back)
}

// Does the guest keep state between calls? (Is a plugin "alive" or reset?)
static mut COUNTER: u64 = 0;
static mut HEAP: Option<Vec<u8>> = None;

#[plugin_fn]
pub fn bump(_input: ()) -> FnResult<String> {
    unsafe {
        COUNTER += 1;
        let h = std::ptr::addr_of_mut!(HEAP);
        if (*h).is_none() { *h = Some(vec![7u8; 1024 * 1024]); }
        Ok(format!("counter={} heap={}", COUNTER, (*h).as_ref().unwrap().len()))
    }
}

// A guest that wants to WAIT for its own host operation to finish,
// the way a molf plugin author wants to write `cx.process("git").run().await`.
#[plugin_fn]
pub fn wait_for_op(_input: ()) -> FnResult<String> {
    // Extism has no way to yield back to the host and be resumed.
    // The only "wait" available is to block inside a host call.
    let id = unsafe { process_start("git status".to_string())? };
    Ok(format!("started {id}, and now I cannot await it"))
}

#[plugin_fn]
pub fn eat_memory(mb: String) -> FnResult<String> {
    let mb: usize = mb.parse().unwrap_or(256);
    let mut keep: Vec<Vec<u8>> = Vec::new();
    for _ in 0..mb { keep.push(vec![9u8; 1024 * 1024]); }
    Ok(format!("allocated {} MiB", keep.len()))
}
