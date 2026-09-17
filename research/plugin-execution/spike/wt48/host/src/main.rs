use std::time::Instant;
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};

wasmtime::component::bindgen!({ path: "../wit", world: "plugin" });

struct Ctx { table: ResourceTable, wasi: wasmtime_wasi::WasiCtx }
impl wasmtime_wasi::WasiView for Ctx {
    fn ctx(&mut self) -> wasmtime_wasi::WasiCtxView<'_> {
        wasmtime_wasi::WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

impl molf::plugin::types::Host for Ctx {}
impl molf::plugin::hostops::Host for Ctx {
    fn process_start(&mut self, _cmd: String) -> u64 { 42 }
}

fn main() -> wasmtime::Result<()> {
    let path = std::env::args().nth(1).unwrap();
    let mut cfg = Config::new();
    cfg.wasm_component_model(true);
    cfg.epoch_interruption(true);
    let engine = Engine::new(&cfg)?;

    let bytes = std::fs::read(&path)?;
    let t = Instant::now();
    let component = Component::new(&engine, &bytes)?;
    println!("[compile] {:?} for {} bytes", t.elapsed(), bytes.len());

    let mut linker: Linker<Ctx> = Linker::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    Plugin::add_to_linker::<Ctx, wasmtime::component::HasSelf<Ctx>>(&mut linker, |c| c)?;

    let mut store = Store::new(&engine, Ctx { table: ResourceTable::new(), wasi: wasmtime_wasi::WasiCtxBuilder::new().build() });
    store.set_epoch_deadline(1);
    store.epoch_deadline_trap();

    let t = Instant::now();
    let plugin = Plugin::instantiate(&mut store, &component, &linker)?;
    println!("[instantiate] {:?}", t.elapsed());

    // watchdog thread: exactly molf's PL9 and extism's timer.rs
    let e = engine.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(1000));
        e.increment_epoch();
    });

    let nthreads = || std::fs::read_dir("/proc/self/task").map(|d| d.count()).unwrap_or(0);
    println!("[threads] after instantiate (WASI linked, not yet used): {}", nthreads());
    // force wasmtime-wasi's lazy tokio runtime to come up the way any WASI call would
    wasmtime_wasi::runtime::in_tokio(async {});
    println!("[threads] after the first wasmtime-wasi call: {}", nthreads());

    let n = 2000;
    let mut total = std::time::Duration::ZERO;
    let mut best = std::time::Duration::from_secs(9);
    for _ in 0..n {
        store.set_epoch_deadline(2);
        let t = Instant::now();
        let out = plugin.call_echo(&mut store, "ping")?;
        let d = t.elapsed();
        assert_eq!(out, "ping");
        total += d; if d < best { best = d; }
    }
    println!("[echo]  n={n} best={best:?} mean={:?}", total / n);

    let mut total = std::time::Duration::ZERO;
    for _ in 0..1000 {
        store.set_epoch_deadline(2);
        let t = Instant::now();
        let s = plugin.call_render(&mut store)?;
        total += t.elapsed();
        std::hint::black_box(s);
    }
    println!("[render] mean={:?}", total / 1000);

    let mut total = std::time::Duration::ZERO;
    for _ in 0..2000 {
        store.set_epoch_deadline(2);
        let t = Instant::now();
        let s = plugin.call_call_host(&mut store, "git status")?;
        total += t.elapsed();
        std::hint::black_box(s);
    }
    println!("[host_fn] mean={:?}", total / 2000);

    for _ in 0..3 { store.set_epoch_deadline(2); println!("[state] {}", plugin.call_bump(&mut store)?); }

    store.set_epoch_deadline(1);
    let t = Instant::now();
    match plugin.call_spin_forever(&mut store) {
        Ok(v) => println!("[epoch] UNEXPECTED OK {v}"),
        Err(e) => println!("[epoch] trapped after {:?}: {}", t.elapsed(), e.to_string().lines().next().unwrap_or("")),
    }
    Ok(())
}
