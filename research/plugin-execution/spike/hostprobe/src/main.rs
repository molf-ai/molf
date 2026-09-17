use anyhow::Result;
use std::time::{Duration, Instant};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};
use wasmtime_wasi::p2::bindings::Command;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};
use wasmtime_wasi_http::{WasiHttpCtx, WasiHttpCtxView, WasiHttpView};

struct State {
    ctx: WasiCtx,
    table: ResourceTable,
    http: WasiHttpCtx,
    hooks: [(); 0],
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.ctx, table: &mut self.table }
    }
}
impl WasiHttpView for State {
    fn http(&mut self) -> WasiHttpCtxView<'_> {
        WasiHttpCtxView { hooks: &mut self.hooks, table: &mut self.table, ctx: &mut self.http }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let path = std::env::args().nth(1).expect("wasm path");
    let timeout_ms: u64 = std::env::args().nth(2).map(|s| s.parse().unwrap()).unwrap_or(10_000);

    let mut config = Config::new();
    config.wasm_component_model(true);
    config.epoch_interruption(true);
    let engine = Engine::new(&config)?;

    // epoch ticker: 50 ms
    {
        let e = engine.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(50));
            e.increment_epoch();
        });
    }

    let mut linker = Linker::<State>::new(&engine);
    wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
    wasmtime_wasi_http::p2::add_only_http_to_linker_async(&mut linker)?;

    let component = Component::from_file(&engine, &path)?;

    let mut builder = WasiCtx::builder();
    builder.inherit_stdio();
    if std::env::var("ALLOW_NET").is_ok() {
        builder.allow_tcp(true).allow_udp(true).allow_ip_name_lookup(true);
        builder.socket_addr_check(|addr, use_| {
            Box::pin(async move {
                let ok = addr.port() != 9; // toy allowlist: deny discard port
                eprintln!("[host] socket check {addr} {use_:?} -> {ok}");
                ok
            })
        });
    }
    let mut store = Store::new(
        &engine,
        State {
            ctx: builder.build(),
            table: ResourceTable::new(),
            http: WasiHttpCtx::new(),
            hooks: [],
        },
    );
    store.set_epoch_deadline(1);
    store.epoch_deadline_async_yield_and_update(1);

    let t0 = Instant::now();
    let fut = async {
        let command = Command::instantiate_async(&mut store, &component, &linker).await?;
        command.wasi_cli_run().call_run(&mut store).await
    };
    match tokio::time::timeout(Duration::from_millis(timeout_ms), fut).await {
        Ok(Ok(r)) => println!("RESULT ok={:?} elapsed={:?}", r, t0.elapsed()),
        Ok(Err(e)) => println!("RESULT trap={e:#} elapsed={:?}", t0.elapsed()),
        Err(_) => println!("RESULT TIMED-OUT-AND-CANCELLED after {:?}", t0.elapsed()),
    }
    println!("host still alive, doing more work...");
    tokio::time::sleep(Duration::from_millis(50)).await;
    println!("host fine.");
    Ok(())
}
