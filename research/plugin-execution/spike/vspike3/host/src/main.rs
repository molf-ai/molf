use anyhow::Result;
use wasmtime::component::{Component, ComponentType, Lift, Linker, Lower, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreContextMut};
use wasmtime_wasi::p2::bindings::sync::Command;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

#[derive(ComponentType, Lift, Lower, Debug, Clone)]
#[component(record)]
struct Delivery {
    channel: u32,
    seq: u64,
}

// v1 shape of spawn-spec
#[derive(ComponentType, Lift, Lower, Debug)]
#[component(record)]
struct SpawnSpec {
    program: String,
    args: Vec<String>,
}

// v2 shape: one extra field appended
#[derive(ComponentType, Lift, Lower, Debug)]
#[component(record)]
struct SpawnSpec2 {
    program: String,
    args: Vec<String>,
    cwd: String,
}

#[derive(ComponentType, Lift, Lower, Debug)]
#[component(variant)]
enum ProcEvent {
    #[component(name = "started")]
    Started(u64),
    #[component(name = "exited")]
    Exited(i32),
}

// v2 shape: one extra case appended
#[derive(ComponentType, Lift, Lower, Debug)]
#[component(variant)]
enum ProcEvent2 {
    #[component(name = "started")]
    Started(u64),
    #[component(name = "exited")]
    Exited(i32),
    #[component(name = "stalled")]
    Stalled,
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

fn add_mailbox(linker: &mut Linker<Ctx>, iface: &str) -> Result<()> {
    let mut i = linker.instance(iface)?;
    i.func_wrap("channels", |_s: StoreContextMut<'_, Ctx>, (): ()| {
        Ok((vec![("core".to_string(), 0u32), ("ui".to_string(), 1u32), ("proc".to_string(), 2u32)],))
    })?;
    i.func_wrap("recv", |_s: StoreContextMut<'_, Ctx>, (): ()| {
        Ok((Ok::<Delivery, u32>(Delivery { channel: 2, seq: 42 }),))
    })?;
    Ok(())
}

fn main() -> Result<()> {
    let path = std::env::args().nth(1).expect("usage: host <guest.wasm> <mode>");
    let mode = std::env::args().nth(2).unwrap_or_else(|| "same".into());

    let mut cfg = Config::new();
    cfg.wasm_component_model(true);
    let engine = Engine::new(&cfg)?;
    let component = Component::from_file(&engine, &path)?;

    // --- Test 4: enumerate imports BEFORE instantiation ---
    println!("IMPORTS of {path}:");
    for (name, _item) in component.component_type().imports(&engine) {
        println!("    {name}");
    }

    let mut linker = Linker::<Ctx>::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    add_mailbox(&mut linker, "molf:spike3/mailbox@0.1.0")?;

    match mode.as_str() {
        // baseline: host offers exactly what the guest was built against
        "same" => {
            let mut p = linker.instance("molf:spike3/proc@0.1.0")?;
            p.func_wrap("spawn", |_s: StoreContextMut<'_, Ctx>, (spec,): (SpawnSpec,)| {
                println!("host: spawn {spec:?}");
                Ok((7u64,))
            })?;
            p.func_wrap("take-event", |_s: StoreContextMut<'_, Ctx>, (): ()| {
                Ok((Some(ProcEvent::Started(1234)),))
            })?;
        }
        // TEST 1: add a NEW FUNCTION to an interface the old guest already imports
        "addfunc" => {
            let mut p = linker.instance("molf:spike3/proc@0.1.0")?;
            p.func_wrap("spawn", |_s: StoreContextMut<'_, Ctx>, (spec,): (SpawnSpec,)| {
                println!("host: spawn {spec:?}");
                Ok((7u64,))
            })?;
            p.func_wrap("take-event", |_s: StoreContextMut<'_, Ctx>, (): ()| {
                Ok((Some(ProcEvent::Started(1234)),))
            })?;
            // brand new function, unknown to the old guest
            p.func_wrap("kill", |_s: StoreContextMut<'_, Ctx>, (id, sig): (u64, u32)| {
                println!("host: kill {id} {sig}");
                Ok(())
            })?;
            p.func_wrap("set-limits", |_s: StoreContextMut<'_, Ctx>, (n,): (u32,)| {
                println!("host: set-limits {n}");
                Ok(())
            })?;
        }
        // TEST 2: append a FIELD to a record used as a parameter
        "addfield" => {
            let mut p = linker.instance("molf:spike3/proc@0.1.0")?;
            p.func_wrap("spawn", |_s: StoreContextMut<'_, Ctx>, (spec,): (SpawnSpec2,)| {
                println!("host: spawn {spec:?}");
                Ok((7u64,))
            })?;
            p.func_wrap("take-event", |_s: StoreContextMut<'_, Ctx>, (): ()| {
                Ok((Some(ProcEvent::Started(1234)),))
            })?;
        }
        // TEST 3: append a CASE to a variant used as a return value
        "addcase" => {
            let mut p = linker.instance("molf:spike3/proc@0.1.0")?;
            p.func_wrap("spawn", |_s: StoreContextMut<'_, Ctx>, (spec,): (SpawnSpec,)| {
                println!("host: spawn {spec:?}");
                Ok((7u64,))
            })?;
            p.func_wrap("take-event", |_s: StoreContextMut<'_, Ctx>, (): ()| {
                Ok((Some(ProcEvent2::Started(1234)),))
            })?;
        }
        // TEST 5: keep 0.1.0 AND publish a reshaped 0.2.0 next to it
        "newver" => {
            let mut p = linker.instance("molf:spike3/proc@0.1.0")?;
            p.func_wrap("spawn", |_s: StoreContextMut<'_, Ctx>, (spec,): (SpawnSpec,)| {
                println!("host: spawn(v1) {spec:?}");
                Ok((7u64,))
            })?;
            p.func_wrap("take-event", |_s: StoreContextMut<'_, Ctx>, (): ()| {
                Ok((Some(ProcEvent::Started(1234)),))
            })?;
            let mut p2 = linker.instance("molf:spike3/proc@0.2.0")?;
            p2.func_wrap("spawn", |_s: StoreContextMut<'_, Ctx>, (spec,): (SpawnSpec2,)| {
                println!("host: spawn(v2) {spec:?}");
                Ok((7u64,))
            })?;
            p2.func_wrap("take-event", |_s: StoreContextMut<'_, Ctx>, (): ()| {
                Ok((Some(ProcEvent2::Started(1234)),))
            })?;
            // TEST 6: a whole new interface the old guest never heard of
            let mut n = linker.instance("molf:spike3/net@0.1.0")?;
            n.func_wrap("fetch", |_s: StoreContextMut<'_, Ctx>, (u,): (String,)| {
                println!("host: fetch {u}");
                Ok((0u64,))
            })?;
        }
        // TEST 7: host DROPS an interface the guest imports
        "drop" => {
            // proc@0.1.0 is simply not provided
        }
        other => anyhow::bail!("unknown mode {other}"),
    }

    let mut store = Store::new(
        &engine,
        Ctx {
            wasi: WasiCtx::builder().inherit_stdout().inherit_stderr().build(),
            table: ResourceTable::new(),
        },
    );
    println!("MODE={mode}");
    let cmd = match Command::instantiate(&mut store, &component, &linker) {
        Ok(c) => c,
        Err(e) => {
            println!("RESULT[{mode}]: INSTANTIATE FAILED: {e:?}");
            return Ok(());
        }
    };
    match cmd.wasi_cli_run().call_run(&mut store) {
        Ok(r) => println!("RESULT[{mode}]: ran, returned {r:?}"),
        Err(e) => println!("RESULT[{mode}]: trapped: {e:?}"),
    }
    Ok(())
}
