//! Host for the component-model variant (A): bindgen!, Canonical ABI, no codec.

use anyhow::{Context, Result};
use std::time::Instant;
use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Engine, Store};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "../../wit-drift",
    world: "plugin",
});

struct State {
    calls: u32,
    wasi: WasiCtx,
    table: wasmtime::component::ResourceTable,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

impl molf::skeptic::host::Host for State {
    fn http_request(&mut self, _req: String) -> String {
        self.calls += 1;
        r#"{"status":200,"body":"ok"}"#.to_string()
    }
}

fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("usage: host-comp <guest.wasm>")?;

    let mut config = Config::new();
    config.wasm_component_model(true);
    let t0 = Instant::now();
    let engine = Engine::new(&config)?;
    let engine_ms = t0.elapsed();

    let t0 = Instant::now();
    let component = Component::from_file(&engine, &path)?;
    let compile = t0.elapsed();

    let mut linker: Linker<State> = Linker::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    molf::skeptic::host::add_to_linker::<State, wasmtime::component::HasSelf<State>>(&mut linker, |s| s)?;

    let mut store = Store::new(&engine, State { calls: 0, wasi: WasiCtxBuilder::new().build(), table: Default::default() });
    let t0 = Instant::now();
    let plugin = Plugin::instantiate(&mut store, &component, &linker)?;
    let instantiate = t0.elapsed();

    let snap = plugin.call_render(&mut store)?;
    println!(
        "snapshot: {} nodes, root {}, first row {:?}",
        snap.nodes.len(),
        snap.root,
        snap.nodes.get(7).and_then(|n| n.text.clone())
    );
    assert_eq!(snap.nodes.len(), 20);

    let n = 20_000;
    let t0 = Instant::now();
    let mut sink = 0usize;
    for _ in 0..n {
        let snap = plugin.call_render(&mut store)?;
        sink += snap.nodes.len();
    }
    println!("render round trip (call + Canonical ABI lift to host structs): {:?} ({} calls)", t0.elapsed() / n, n);

    let t0 = Instant::now();
    for _ in 0..n {
        let s = plugin.call_fetch(&mut store, "GET https://api.github.com/user")?;
        sink += s.len();
    }
    println!("host import round trip (string in, string out): {:?}", t0.elapsed() / n);

    println!(
        "engine {:?}, compile {:?}, instantiate {:?}, host calls {}, sink {}",
        engine_ms, compile, instantiate, store.data().calls, sink
    );
    Ok(())
}
