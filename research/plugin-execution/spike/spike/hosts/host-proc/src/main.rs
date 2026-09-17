//! Handing a child process's stdout to the guest as a `wasi:io` input-stream
//! resource, instead of buffering it and delivering an event with the bytes.
use std::time::Instant;
use wasmtime::{
    Config, Engine, Store,
    component::{Component, Linker, Resource, ResourceTable},
};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};
use wasmtime_wasi_io::streams::DynInputStream;

wasmtime::component::bindgen!({
    path: "../../wit-proc",
    world: "proc",
    imports: { default: trappable },
    require_store_data_send: true,
    with: {
        "wasi:io/streams": wasmtime_wasi::p2::bindings::io::streams,
        "wasi:io/error": wasmtime_wasi::p2::bindings::io::error,
        "wasi:io/poll": wasmtime_wasi::p2::bindings::io::poll,
    },
});

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
}
impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

impl molf::proc::host::Host for State {
    fn spawn(&mut self, cmd: String) -> wasmtime::Result<Resource<DynInputStream>> {
        // wasmtime-wasi wraps any tokio AsyncRead as a WASI input-stream.
        let mut child = wasmtime_wasi::runtime::with_ambient_tokio_runtime(|| {
            tokio::process::Command::new("sh")
                .arg("-c")
                .arg(&cmd)
                .stdout(std::process::Stdio::piped())
                .spawn()
        })?;
        let stdout = child.stdout.take().expect("piped");
        // Keep the child alive; reaping it is the host's business, not the guest's.
        wasmtime_wasi::runtime::spawn(async move {
            let _ = child.wait().await;
        });
        let stream: DynInputStream =
            Box::new(wasmtime_wasi::p2::pipe::AsyncReadStream::new(stdout));
        Ok(self.table.push(stream)?)
    }
}

fn main() -> wasmtime::Result<()> {
    let wasm = std::env::args().nth(1).expect("usage: host-proc <wasm> [cmd]");
    let cmd = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "for i in $(seq 1 5); do echo chunk $i; sleep 0.05; done".into());
    let engine = Engine::new(&Config::new())?;
    let component = Component::from_file(&engine, &wasm)?;
    let mut linker: Linker<State> = Linker::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    // Only our own interface: wasi:io is already in the linker from wasmtime-wasi.
    molf::proc::host::add_to_linker::<_, wasmtime::component::HasSelf<State>>(&mut linker, |s| s)?;

    let mut store = Store::new(
        &engine,
        State {
            wasi: WasiCtxBuilder::new().inherit_stdout().inherit_stderr().build(),
            table: ResourceTable::new(),
        },
    );
    let proc = Proc::instantiate(&mut store, &component, &linker)?;
    let t = Instant::now();
    let out = proc.call_drain(&mut store, &cmd)?;
    println!("guest said: {out}   (took {:?})", t.elapsed());
    Ok(())
}
