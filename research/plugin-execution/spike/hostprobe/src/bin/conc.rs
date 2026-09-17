use anyhow::Result;
use std::time::{Duration, Instant};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};
use wasmtime_wasi::p2::bindings::Command;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};
use wasmtime_wasi_http::{WasiHttpCtx, WasiHttpCtxView, WasiHttpView};

struct State { ctx: WasiCtx, table: ResourceTable, http: WasiHttpCtx, hooks: [(); 0] }
impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> { WasiCtxView { ctx: &mut self.ctx, table: &mut self.table } }
}
impl WasiHttpView for State {
    fn http(&mut self) -> WasiHttpCtxView<'_> {
        WasiHttpCtxView { hooks: &mut self.hooks, table: &mut self.table, ctx: &mut self.http }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let path = std::env::args().nth(1).expect("wasm");
    let n: usize = std::env::args().nth(2).map(|s| s.parse().unwrap()).unwrap_or(5);

    let mut config = Config::new();
    config.wasm_component_model(true);
    config.epoch_interruption(true);
    let engine = Engine::new(&config)?;
    { let e = engine.clone(); std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(20)); e.increment_epoch(); }); }

    let mut linker = Linker::<State>::new(&engine);
    wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
    wasmtime_wasi_http::p2::add_only_http_to_linker_async(&mut linker)?;
    let component = Component::from_file(&engine, &path)?;

    let t0 = Instant::now();
    let mut set = Vec::new();
    for i in 0..n {
        let engine = engine.clone();
        let linker = linker.clone();
        let component = component.clone();
        set.push(async move {
            let mut b = WasiCtx::builder(); b.inherit_stdio();
            let mut store = Store::new(&engine, State {
                ctx: b.build(), table: ResourceTable::new(),
                http: WasiHttpCtx::new(), hooks: [] });
            store.set_epoch_deadline(1);
            store.epoch_deadline_async_yield_and_update(1);
            let cmd = Command::instantiate_async(&mut store, &component, &linker).await.unwrap();
            let _ = cmd.wasi_cli_run().call_run(&mut store).await;
            (i, t0.elapsed())
        });
    }
    let results = futures::future::join_all(set).await;
    for (i, d) in results { println!("instance {i} finished at {d:?}"); }
    println!("TOTAL {:?} for {n} instances on ONE OS thread", t0.elapsed());
    Ok(())
}
