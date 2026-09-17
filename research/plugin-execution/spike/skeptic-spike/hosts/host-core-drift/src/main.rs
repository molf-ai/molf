//! Host for the core-wasm variant (B): no component model, no WASI.
//! Own memory protocol (ptr<<32 | len), own codec, own host imports.

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::time::Instant;
use wasmtime::{Caller, Config, Engine, Extern, Instance, Linker, Memory, Module, Store, TypedFunc};

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
enum Kind {
    Stack, Row, Text, Mono, Divider, Button, Field, Tabs, Items, Badge, Progress,
}

#[derive(Deserialize, Debug)]
struct Node {
    kind: Kind,
    text: Option<String>,
    id: Option<String>,
    children: Vec<u32>,
}

#[derive(Deserialize, Debug)]
struct Snapshot {
    nodes: Vec<Node>,
    root: u32,
}

struct State {
    calls: u32,
}

fn memory_of(caller: &mut Caller<'_, State>) -> Result<Memory> {
    match caller.get_export("memory") {
        Some(Extern::Memory(m)) => Ok(m),
        _ => Err(anyhow!("guest exports no memory")),
    }
}

fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("usage: host-core <guest.wasm> [msgpack|postcard]")?;
    let codec = std::env::args().nth(2).unwrap_or_else(|| "msgpack".to_string());

    let mut config = Config::new();
    let t0 = Instant::now();
    let engine = Engine::new(&config)?;
    let engine_ms = t0.elapsed();

    let t0 = Instant::now();
    let module = Module::from_file(&engine, &path)?;
    let compile = t0.elapsed();

    let mut linker: Linker<State> = Linker::new(&engine);
    // The one host capability of this spike, hand-written: bytes in, bytes out.
    // Note what this costs: the answer must be written INTO guest memory, which
    // means calling back into the guest's own allocator from inside a host call.
    linker.func_wrap(
        "env",
        "http_request",
        |mut caller: Caller<'_, State>, ptr: u32, len: u32| -> u64 {
            let mem = memory_of(&mut caller).expect("memory");
            let mut req = vec![0u8; len as usize];
            mem.read(&mut caller, ptr as usize, &mut req).expect("read");
            let _req = String::from_utf8(req).unwrap_or_default();
            caller.data_mut().calls += 1;
            // A fixed "response" so the measurement is of the boundary, not of the network.
            let body = br#"{"status":200,"body":"ok"}"#.to_vec();
            let alloc = match caller.get_export("alloc") {
                Some(Extern::Func(f)) => f.typed::<u32, u32>(&caller).expect("alloc type"),
                _ => panic!("guest exports no alloc"),
            };
            // Re-entering the guest from inside a host call. Core wasm allows this;
            // the component model traps with "cannot enter component instance".
            let dst = alloc.call(&mut caller, body.len() as u32).expect("alloc call");
            mem.write(&mut caller, dst as usize, &body).expect("write");
            ((dst as u64) << 32) | body.len() as u64
        },
    )?;

    let mut store = Store::new(&engine, State { calls: 0 });
    let t0 = Instant::now();
    let instance: Instance = linker.instantiate(&mut store, &module)?;
    let instantiate = t0.elapsed();

    let memory = instance
        .get_memory(&mut store, "memory")
        .context("guest exports no memory")?;
    let render: TypedFunc<(), u64> = instance.get_typed_func(&mut store, "render")?;
    let alloc: TypedFunc<u32, u32> = instance.get_typed_func(&mut store, "alloc")?;
    let fetch: TypedFunc<(u32, u32), u64> = instance.get_typed_func(&mut store, "fetch")?;

    // --- one call, checked ---
    let packed = render.call(&mut store, ())?;
    let (ptr, len) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
    let mut buf = vec![0u8; len];
    memory.read(&store, ptr, &mut buf)?;
    let snap: Snapshot = match codec.as_str() {
        "postcard" => postcard::from_bytes(&buf)?,
        _ => rmp_serde::from_slice(&buf)?,
    };
    println!(
        "snapshot: {} nodes, root {}, wire {} bytes, first row {:?}",
        snap.nodes.len(),
        snap.root,
        len,
        snap.nodes.get(7).and_then(|n| n.text.clone())
    );
    println!("kinds: {:?}", snap.nodes.iter().map(|n| n.kind).collect::<Vec<_>>());
    assert_eq!(snap.nodes.len(), 20);

    // --- round trip: call + decode into host structs ---
    let n = 20_000;
    let t0 = Instant::now();
    let mut sink = 0usize;
    for _ in 0..n {
        let packed = render.call(&mut store, ())?;
        let (ptr, len) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
        let mut buf = vec![0u8; len];
        memory.read(&store, ptr, &mut buf)?;
        let snap: Snapshot = match codec.as_str() {
            "postcard" => postcard::from_bytes(&buf)?,
            _ => rmp_serde::from_slice(&buf)?,
        };
        sink += snap.nodes.len();
    }
    let per = t0.elapsed() / n;
    println!("render round trip (call + copy + decode to host structs): {:?} ({} calls)", per, n);

    // --- decode alone, to split the cost ---
    let packed = render.call(&mut store, ())?;
    let (ptr, len) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
    let mut buf = vec![0u8; len];
    memory.read(&store, ptr, &mut buf)?;
    let t0 = Instant::now();
    for _ in 0..n {
        let snap: Snapshot = match codec.as_str() {
            "postcard" => postcard::from_bytes(&buf)?,
            _ => rmp_serde::from_slice(&buf)?,
        };
        sink += snap.nodes.len();
    }
    println!("decode alone: {:?}", t0.elapsed() / n);

    // --- host import round trip (guest -> host -> guest memory -> guest) ---
    let req = b"GET https://api.github.com/user";
    let rptr = alloc.call(&mut store, req.len() as u32)?;
    memory.write(&mut store, rptr as usize, req)?;
    let t0 = Instant::now();
    for _ in 0..n {
        let packed = fetch.call(&mut store, (rptr, req.len() as u32))?;
        sink += (packed & 0xffff) as usize;
    }
    println!("host import round trip (bytes in, bytes out): {:?}", t0.elapsed() / n);

    println!(
        "engine {:?}, compile {:?}, instantiate {:?}, host calls {}, sink {}",
        engine_ms, compile, instantiate, store.data().calls, sink
    );
    Ok(())
}
