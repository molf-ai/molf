//! Does NOT compile on purpose: while a guest is parked on a fiber, the future
//! holds `&mut Store`, so the same store cannot serve a second export.
use wasmtime::{Engine, Store, component::{Component, Linker, ResourceTable}};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

struct S { wasi: WasiCtx, table: ResourceTable }
impl WasiView for S {
    fn ctx(&mut self) -> WasiCtxView<'_> { WasiCtxView { ctx: &mut self.wasi, table: &mut self.table } }
}

fn main() -> wasmtime::Result<()> {
    let engine = Engine::default();
    let component = Component::from_file(&engine, std::env::args().nth(1).unwrap())?;
    let mut linker: Linker<S> = Linker::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    let mut store = Store::new(&engine, S { wasi: WasiCtxBuilder::new().build(), table: ResourceTable::new() });
    let inst = futures::executor::block_on(linker.instantiate_async(&mut store, &component))?;
    let work = inst.get_typed_func::<(u32,), (u64,)>(&mut store, "work")?;
    let ping = inst.get_typed_func::<(), (u64,)>(&mut store, "ping")?;

    let mut parked = Box::pin(work.call_async(&mut store, (100,)));
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    let _ = parked.as_mut().poll(&mut cx); // guest is now suspended inside the import

    // The line the whole question is about:
    let _ = ping.call(&mut store, ());
    Ok(())
}
