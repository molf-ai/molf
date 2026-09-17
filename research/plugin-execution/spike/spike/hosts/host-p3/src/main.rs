//! WASI 0.3 (`wasi:http@0.3`) end to end: the guest awaits an HTTP request via
//! a native-async import while the host calls another export of the SAME
//! instance.
use std::time::{Duration, Instant};
use wasmtime::{
    Config, Engine, Store,
    component::{Component, Linker, ResourceTable},
};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};
use wasmtime_wasi_http::{WasiHttpCtx, WasiHttpCtxView, WasiHttpView};

wasmtime::component::bindgen!({
    path: "../../wit-p3",
    world: "plug",
    imports: { default: async },
    exports: { default: async },
});

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    http: WasiHttpCtx,
}
impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}
impl WasiHttpView for State {
    fn http(&mut self) -> WasiHttpCtxView<'_> {
        WasiHttpCtxView { ctx: &mut self.http, table: &mut self.table, hooks: wasmtime_wasi_http::default_hooks() }
    }
}

fn main() -> wasmtime::Result<()> {
    let wasm = std::env::args().nth(1).expect("usage: host-p3 <wasm> [url]");
    let url = std::env::args().nth(2).unwrap_or_else(|| "https://example.com/".into());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let mut config = Config::new();
    config.concurrency_support(true);
    let engine = Engine::new(&config)?;
    let component = Component::from_file(&engine, &wasm)?;
    let mut linker: Linker<State> = Linker::new(&engine);
    // Rust std for wasm32-wasip2 still imports wasi:io@0.2 for stdio and panics.
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    wasmtime_wasi::p3::add_to_linker(&mut linker)?;
    wasmtime_wasi_http::p3::add_to_linker(&mut linker)?;

    let mut store = Store::new(
        &engine,
        State {
            wasi: WasiCtxBuilder::new().inherit_stdout().inherit_stderr().build(),
            table: ResourceTable::new(),
            http: WasiHttpCtx::new(),
        },
    );
    let plug = rt.block_on(Plug::instantiate_async(&mut store, &component, &linker))?;

    let t0 = Instant::now();
    rt.block_on(store.run_concurrent(async |accessor| {
        let fetching = async {
            let t = Instant::now();
            let r = plug.call_fetch(accessor, url.clone()).await;
            println!("  fetch -> {r:?} after {:?}", t.elapsed());
        };
        let probe = async {
            for i in 0..6u32 {
                let r = plug.call_ping(accessor).await;
                println!("  ping #{i} -> {:?} at t+{:?}", r.is_ok(), t0.elapsed());
                let (tx, rx) = futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(20));
                    let _ = tx.send(());
                });
                let _ = rx.await;
            }
        };
        futures::future::join(fetching, probe).await;
    }))?;
    println!("total {:?}", t0.elapsed());
    Ok(())
}
