//! Three ways to make a guest wait, measured against one another.
//!   sync    — the host import blocks the calling thread
//!   async   — the host import is a future, the guest sits on a wasmtime fiber
//!   event   — short import, completion delivered by a later call
use anyhow::Result;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use wasmtime::{
    Config, Engine, Store, StoreContextMut,
    component::{Component, Func, Instance, Linker, ResourceTable, TypedFunc},
};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    /// Kept so a host import can try to re-enter the same instance.
    ping: Option<Func>,
    ops: Arc<AtomicU64>,
}
impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1).map(str::to_string))
        })
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn new_store(engine: &Engine) -> Store<State> {
    let mut s = Store::new(
        engine,
        State {
            wasi: WasiCtxBuilder::new().inherit_stdout().inherit_stderr().build(),
            table: ResourceTable::new(),
            ping: None,
            ops: Arc::new(AtomicU64::new(0)),
        },
    );
    // With epoch_interruption on, a store's deadline starts at 0 and every call
    // traps at once unless a deadline is set. Individual tests lower it.
    s.set_epoch_deadline(u64::MAX);
    s
}

fn sync_linker(engine: &Engine, reenter: bool) -> Result<Linker<State>> {
    let mut linker: Linker<State> = Linker::new(engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    let mut i = linker.instance("molf:wait/host@0.1.0")?;
    i.func_wrap(
        "sleep-blocking",
        move |mut caller: StoreContextMut<'_, State>, (ms,): (u32,)| -> wasmtime::Result<(u64,)> {
            if reenter {
                // Probe: can a host import call back into the same instance?
                let ping = caller.data().ping.unwrap();
                let ping: TypedFunc<(), (u64,)> = ping.typed(&caller)?;
                match ping.call(&mut caller, ()) {
                    Ok(v) => println!("    REENTER-OK {v:?}"),
                    Err(e) => println!("    REENTER-ERR {e}"),
                }
            }
            std::thread::sleep(Duration::from_millis(ms as u64));
            Ok((ms as u64,))
        },
    )?;
    i.func_wrap("start", |mut caller: StoreContextMut<'_, State>, (ms,): (u32,)| -> wasmtime::Result<(u64,)> {
        let id = caller.data().ops.fetch_add(1, Ordering::Relaxed) + 1;
        let ops = caller.data().ops.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms as u64));
            ops.fetch_add(1000, Ordering::Relaxed);
        });
        Ok((id,))
    })?;
    i.func_wrap("poll", |_c: StoreContextMut<'_, State>, (_id,): (u64,)| -> wasmtime::Result<(bool,)> {
        Ok((false,))
    })?;
    Ok(linker)
}

fn async_linker(engine: &Engine) -> Result<Linker<State>> {
    let mut linker: Linker<State> = Linker::new(engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    let mut i = linker.instance("molf:wait/host@0.1.0")?;
    i.func_wrap_async(
        "sleep-blocking",
        |_caller: StoreContextMut<'_, State>, (ms,): (u32,)| {
            Box::new(async move {
                // No tokio: a plain timer thread plus a oneshot is enough to
                // suspend the fiber.
                let (tx, rx) = futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(ms as u64));
                    let _ = tx.send(());
                });
                let _ = rx.await;
                Ok((ms as u64,))
            })
        },
    )?;
    i.func_wrap("start", |_c: StoreContextMut<'_, State>, (ms,): (u32,)| -> wasmtime::Result<(u64,)> {
        Ok((ms as u64,))
    })?;
    i.func_wrap("poll", |_c: StoreContextMut<'_, State>, (_id,): (u64,)| -> wasmtime::Result<(bool,)> {
        Ok((false,))
    })?;
    Ok(linker)
}

fn exports(store: &mut Store<State>, inst: &Instance) -> Result<(TypedFunc<(u32,), (u64,)>, TypedFunc<(), (u64,)>, TypedFunc<(u64,), (u64,)>, TypedFunc<(u32,), (u64,)>)> {
    let work = inst.get_typed_func::<(u32,), (u64,)>(&mut *store, "work")?;
    let ping = inst.get_typed_func::<(), (u64,)>(&mut *store, "ping")?;
    let spin = inst.get_typed_func::<(u64,), (u64,)>(&mut *store, "spin")?;
    let ev = inst.get_typed_func::<(u32,), (u64,)>(&mut *store, "event-style")?;
    let f = inst.get_func(&mut *store, "ping").unwrap();
    store.data_mut().ping = Some(f);
    Ok((work, ping, spin, ev))
}

fn main() -> Result<()> {
    let wasm = std::env::args().nth(1).expect("usage: host-wait <wasm>");
    let mut config = Config::new();
    config.epoch_interruption(true);
    let engine = Engine::new(&config)?;
    let component = Component::from_file(&engine, &wasm)?;

    // ---- (a) sync blocking import -------------------------------------
    {
        let linker = sync_linker(&engine, false)?;
        let mut store = new_store(&engine);
        let inst = linker.instantiate(&mut store, &component)?;
        let (work, ping, _spin, ev) = exports(&mut store, &inst)?;

        let mut best = Duration::from_secs(9);
        for _ in 0..200 {
            let t = Instant::now();
            ping.call(&mut store, ())?;
            best = best.min(t.elapsed());
        }
        println!("a/sync  ping via call (best of 200)  = {best:?}");

        let t = Instant::now();
        work.call(&mut store, (100,))?;
        println!("a/sync  work(100ms) held the store   = {:?}", t.elapsed());

        let t = Instant::now();
        ev.call(&mut store, (100,))?;
        println!("a/sync  event-style(100ms) returned  = {:?}", t.elapsed());
    }

    // ---- reentrancy probe ---------------------------------------------
    {
        println!("\nreentrancy: host import tries to call `ping` of the same instance");
        let linker = sync_linker(&engine, true)?;
        let mut store = new_store(&engine);
        let inst = linker.instantiate(&mut store, &component)?;
        let (work, _ping, _spin, _ev) = exports(&mut store, &inst)?;
        match work.call(&mut store, (1,)) {
            Ok(_) => {
                println!("    outer work returned");
            }
            Err(e) => println!("    outer work failed: {e}"),
        }
    }

    // ---- (b) async import on a fiber -----------------------------------
    {
        println!("\nb/async: import is a future, guest sits on a wasmtime fiber");
        let linker = async_linker(&engine)?;
        let mut store = new_store(&engine);
        let inst = futures::executor::block_on(linker.instantiate_async(&mut store, &component))?;
        let (work, ping, _spin, _ev) = exports(&mut store, &inst)?;

        // fiber cost: async no-op call vs sync no-op call
        let mut best_async = Duration::from_secs(9);
        for _ in 0..200 {
            let t = Instant::now();
            futures::executor::block_on(ping.call_async(&mut store, ()))?;
            
            best_async = best_async.min(t.elapsed());
        }
        println!("b/async ping via call_async (best of 200) = {best_async:?}");

        let t = Instant::now();
        futures::executor::block_on(work.call_async(&mut store, (100,)))?;
        
        println!("b/async work(100ms) = {:?}", t.elapsed());
    }

    // ---- (b2) many suspended fibers: what does one cost? ---------------
    {
        println!("\nb2: N instances suspended inside an async import at once");
        let linker = async_linker(&engine)?;
        let n = 100usize;
        let rss0 = rss_kb();
        let mut futs: Vec<std::pin::Pin<Box<dyn Future<Output = wasmtime::Result<(u64,)>>>>> =
            Vec::new();
        let t = Instant::now();
        for _ in 0..n {
            // Leaked on purpose: each suspended call must own its store for the
            // whole time it is parked, and this is a measurement fixture.
            let store: &'static mut Store<State> = Box::leak(Box::new(new_store(&engine)));
            let inst = futures::executor::block_on(linker.instantiate_async(&mut *store, &component))?;
            let work = inst.get_typed_func::<(u32,), (u64,)>(&mut *store, "work")?;
            futs.push(Box::pin(async move { work.call_async(store, (5_000,)).await }));
        }
        let created = t.elapsed();
        let rss1 = rss_kb();
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        let t = Instant::now();
        let mut pending = 0;
        for f in futs.iter_mut() {
            if f.as_mut().poll(&mut cx).is_pending() {
                pending += 1;
            }
        }
        let polled = t.elapsed();
        let rss2 = rss_kb();
        println!(
            "b2: n={n} instantiate+build={created:?} first poll={polled:?} pending={pending}\n    rss {rss0} -> {rss1} -> {rss2} kB  (delta/instance = {} kB)",
            (rss2.saturating_sub(rss0)) as f64 / n as f64
        );
        // Drop the parked futures: does wasmtime unwind the fibers cleanly?
        let t = Instant::now();
        drop(futs);
        println!("b2: dropping {n} parked fibers took {:?}", t.elapsed());
    }

    // ---- (b3) one OS thread, N plugins each waiting 200 ms -------------
    {
        println!("\nb3: one thread drives N plugins that each wait 200 ms");
        let linker = async_linker(&engine)?;
        let n = 100usize;
        let mut futs: Vec<std::pin::Pin<Box<dyn Future<Output = wasmtime::Result<(u64,)>>>>> =
            Vec::new();
        for _ in 0..n {
            let store: &'static mut Store<State> = Box::leak(Box::new(new_store(&engine)));
            let inst = futures::executor::block_on(linker.instantiate_async(&mut *store, &component))?;
            let work = inst.get_typed_func::<(u32,), (u64,)>(&mut *store, "work")?;
            futs.push(Box::pin(async move { work.call_async(store, (200,)).await }));
        }
        let t = Instant::now();
        let res = futures::executor::block_on(futures::future::join_all(futs));
        let ok = res.iter().filter(|r| r.is_ok()).count();
        println!(
            "b3: {ok}/{n} plugins finished in {:?} on ONE thread (serial would be {:?})",
            t.elapsed(),
            Duration::from_millis(200 * n as u64)
        );
    }

    // ---- (c) epochs ----------------------------------------------------
    {
        println!("\nc: epoch interruption");
        let stop = Arc::new(AtomicBool::new(false));
        let e2 = engine.clone();
        let s2 = stop.clone();
        std::thread::spawn(move || {
            while !s2.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
                e2.increment_epoch();
            }
        });

        // c1: sync store, epoch traps a long pure-compute export
        let linker = sync_linker(&engine, false)?;
        let mut store = new_store(&engine);
        store.set_epoch_deadline(10); // ~100 ms of ticks
        let inst = linker.instantiate(&mut store, &component)?;
        let (_w, _p, spin, _e) = exports(&mut store, &inst)?;
        let t = Instant::now();
        match spin.call(&mut store, (20_000_000_000,)) {
            Ok(_) => println!("c1: spin finished without interruption in {:?}", t.elapsed()),
            Err(e) => println!("c1: spin trapped after {:?}: {}", t.elapsed(), e),
        }

        // c2: async store, epoch yields instead of trapping
        let linker = async_linker(&engine)?;
        let mut store = new_store(&engine);
        store.set_epoch_deadline(10);
        store.epoch_deadline_async_yield_and_update(10);
        let inst = futures::executor::block_on(linker.instantiate_async(&mut store, &component))?;
        let (_w, _p, spin, _e) = exports(&mut store, &inst)?;
        let t = Instant::now();
        match futures::executor::block_on(spin.call_async(&mut store, (2_000_000_000,))) {
            Ok(v) => println!("c2: spin yielded and finished in {:?} -> {v:?}", t.elapsed()),
            Err(e) => println!("c2: spin failed after {:?}: {}", t.elapsed(), e),
        }

        // c3: does an epoch interrupt a guest parked inside a blocking import?
        let linker = sync_linker(&engine, false)?;
        let mut store = new_store(&engine);
        store.set_epoch_deadline(2); // ~20 ms
        let inst = linker.instantiate(&mut store, &component)?;
        let (work, _p, _s, _e) = exports(&mut store, &inst)?;
        let t = Instant::now();
        match work.call(&mut store, (500,)) {
            Ok(_) => println!("c3: work(500ms) inside a blocking import was NOT interrupted, took {:?}", t.elapsed()),
            Err(e) => println!("c3: work(500ms) interrupted after {:?}: {}", t.elapsed(), e),
        }
        stop.store(true, Ordering::Relaxed);
    }

    Ok(())
}
