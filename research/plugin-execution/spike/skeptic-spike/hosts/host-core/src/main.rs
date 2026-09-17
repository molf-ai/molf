//! Host for the core-wasm variant (B): no component model, no WASI.
//! Own memory protocol (ptr<<32 | len), own codec, own host imports.

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::time::Instant;
use wasmtime::{Caller, Config, Engine, Extern, Instance, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
enum Kind {
    Stack, Row, Text, Mono, Button, Field, Tabs, Items, Badge, Progress,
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
    stream_left: usize,
    limits: StoreLimits,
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
    config.epoch_interruption(true);
    let t0 = Instant::now();
    let engine = Engine::new(&config)?;
    let engine_ms = t0.elapsed();

    let t0 = Instant::now();
    let module = Module::from_file(&engine, &path)?;
    let compile = t0.elapsed();

    println!("--- imports the module asks for ---");
    for i in module.imports() {
        println!("  {}::{}", i.module(), i.name());
    }
    println!("--- end imports ---");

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

    // A hand-rolled stream import: the B-model replacement for wasi:io/streams.
    linker.func_wrap(
        "env",
        "stream_read",
        |mut caller: Caller<'_, State>, _handle: u32, ptr: u32, len: u32| -> u32 {
            let left = caller.data().stream_left;
            if left == 0 {
                return 0;
            }
            let n = (len as usize).min(left);
            let mem = memory_of(&mut caller).expect("memory");
            let chunk = vec![b'x'; n];
            // one line per 80 bytes, like a log
            let mut chunk = chunk;
            for i in (79..n).step_by(80) {
                chunk[i] = b'\n';
            }
            mem.write(&mut caller, ptr as usize, &chunk).expect("write");
            caller.data_mut().stream_left -= n;
            n as u32
        },
    )?;

    let mut store = Store::new(&engine, State { calls: 0, stream_left: 0, limits: StoreLimitsBuilder::new().memory_size(64 << 20).build() });
    store.limiter(|s| &mut s.limits);
    store.set_epoch_deadline(u64::MAX);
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

    // --- hand-rolled streaming: 11.3 MB through the import, 4 KiB chunks ---
    if let Ok(drain) = instance.get_typed_func::<(u32, u32), u64>(&mut store, "drain") {
        for chunk in [4096u32, 65536] {
            store.data_mut().stream_left = 11_300_000;
            let t0 = Instant::now();
            let packed = drain.call(&mut store, (1, chunk))?;
            let el = t0.elapsed();
            let bytes = packed >> 32;
            println!(
                "stream via own import: {} bytes, {} lines, chunk {} B -> {:?} ({:.1} MB/s)",
                bytes, packed & 0xffff_ffff, chunk, el,
                bytes as f64 / 1e6 / el.as_secs_f64()
            );
        }
    }

    // --- supervision: does a core module obey epochs and StoreLimits? ---
    if let Ok(spin) = instance.get_typed_func::<(), u64>(&mut store, "spin") {
        let e = engine.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(10));
            e.increment_epoch();
        });
        store.set_epoch_deadline(50); // 50 ticks of 10 ms
        let t0 = Instant::now();
        match spin.call(&mut store, ()) {
            Ok(_) => println!("epoch: guest returned?!"),
            Err(e) => println!("epoch interrupt after {:?}: {}", t0.elapsed(), e),
        }
    }
    if let Ok(grow) = instance.get_typed_func::<u32, u64>(&mut store, "grow") {
        store.set_epoch_deadline(u64::MAX);
        match grow.call(&mut store, 200) {
            Ok(n) => println!("memory limit: guest allocated {} MB unchecked?!", n),
            Err(e) => println!("memory limit: {}", e.to_string().lines().next().unwrap_or("")),
        }
    }

    println!(
        "engine {:?}, compile {:?}, instantiate {:?}, host calls {}, sink {}",
        engine_ms, compile, instantiate, store.data().calls, sink
    );
    Ok(())
}
