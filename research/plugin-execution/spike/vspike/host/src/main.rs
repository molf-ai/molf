use anyhow::Result;
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};
use wasmtime_wasi::p2::bindings::sync::Command;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

#[derive(wasmtime::component::ComponentType, wasmtime::component::Lift, wasmtime::component::Lower, Debug)]
#[component(variant)]
enum Request {
    #[component(name = "alpha")]
    Alpha,
    #[component(name = "beta")]
    Beta(String),
}

#[derive(wasmtime::component::ComponentType, wasmtime::component::Lift, wasmtime::component::Lower, Debug)]
#[component(variant)]
enum Event {
    #[component(name = "one")]
    One,
    #[component(name = "two")]
    Two(String),
}

struct Ctx {
    wasi: WasiCtx,
    table: ResourceTable,
}
impl WasiView for Ctx {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

fn main() -> Result<()> {
    let path = std::env::args().nth(1).expect("usage: host <guest.wasm>");
    let send_new = std::env::args().nth(2).is_some();
    let mut cfg = Config::new();
    cfg.wasm_component_model(true);
    let engine = Engine::new(&cfg)?;
    let component = Component::from_file(&engine, &path)?;
    let mut linker = Linker::<Ctx>::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    let mut inst = linker.instance("molf:spike/host@0.1.0")?;
    inst.func_wrap("send-req", |_s: wasmtime::StoreContextMut<'_, Ctx>, (r,): (Request,)| {
        println!("host: got request {r:?}");
        Ok(())
    })?;
    inst.func_wrap("recv-ev", move |_s: wasmtime::StoreContextMut<'_, Ctx>, (): ()| {
        let ev = if send_new { Event::last() } else { Event::Two("world".into()) };
        println!("host: sending event {ev:?}");
        Ok((ev,))
    })?;
    let mut extra = linker.instance("molf:spike/extra@0.1.0")?;
    extra.func_wrap("ping", |_s: wasmtime::StoreContextMut<'_, Ctx>, (): ()| Ok((7u32,)))?;

    let mut store = Store::new(&engine, Ctx {
        wasi: WasiCtx::builder().inherit_stdout().inherit_stderr().build(),
        table: ResourceTable::new(),
    });
    let cmd = match Command::instantiate(&mut store, &component, &linker) {
        Ok(c) => c,
        Err(e) => { println!("HOST: INSTANTIATE FAILED: {e:?}"); return Ok(()); }
    };
    match cmd.wasi_cli_run().call_run(&mut store) {
        Ok(r) => println!("HOST: run returned {r:?}"),
        Err(e) => println!("HOST: run trapped: {e:?}"),
    }
    Ok(())
}

impl Event {
    fn last() -> Event { Event::Two("world".into()) }
}
