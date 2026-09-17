//! Native component-model async (the shape WASI 0.3 uses): can the host call a
//! second export of the SAME instance while the first one is still waiting?
use std::time::{Duration, Instant};
use wasmtime::{
    Config, Engine, Store,
    component::{Accessor, Component, HasSelf, Linker, ResourceTable},
};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "../../wit-async",
    world: "plug",
    imports: { default: async },
    exports: { default: async },
});

static DONE_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static SLEEP_DROPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
struct DropGuard;
impl Drop for DropGuard { fn drop(&mut self) { SLEEP_DROPPED.fetch_add(1, std::sync::atomic::Ordering::SeqCst); } }

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
}
impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}
impl molf::acm::host::Host for State {
    async fn done(&mut self, tag: u32) { DONE_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst); println!("  [host] done({tag}) called"); }
}
impl molf::acm::host::HostWithStore<State> for HasSelf<State> {
    async fn sleep(_accessor: &Accessor<State, Self>, ms: u32) -> u64 {
        // No tokio: a timer thread plus a oneshot. The host task is a plain
        // future; nothing about it is pinned to the guest.
        let _guard = DropGuard;
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms as u64));
            let _ = tx.send(());
        });
        let _ = rx.await;
        std::mem::forget(_guard);
        ms as u64
    }
}

/// Either a bare futures executor or a single-threaded tokio runtime, so the
/// two can be compared on the same code path.
enum Drive {
    Futures,
    Tokio(tokio::runtime::Runtime),
}
impl Drive {
    fn block_on<F: Future>(&self, f: F) -> F::Output {
        match self {
            Drive::Futures => futures::executor::block_on(f),
            Drive::Tokio(rt) => rt.block_on(f),
        }
    }
}

fn main() -> wasmtime::Result<()> {
    let drive = if std::env::args().any(|a| a == "--tokio") {
        println!("driver: tokio current_thread");
        Drive::Tokio(tokio::runtime::Builder::new_current_thread().enable_all().build()?)
    } else {
        println!("driver: futures::executor (no tokio runtime)");
        Drive::Futures
    };
    let wasm = std::env::args().nth(1).expect("usage: host-acm <wasm>");
    let mut config = Config::new();
    config.concurrency_support(true);
    config.epoch_interruption(true);
    let engine = Engine::new(&config)?;
    let component = Component::from_file(&engine, &wasm)?;
    let mut linker: Linker<State> = Linker::new(&engine);
    let wasi_async = std::env::args().any(|a| a == "--wasi-async");
    if wasi_async {
        wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
    } else {
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    }
    println!("WASI p2 linker: {}", if wasi_async { "add_to_linker_async" } else { "add_to_linker_sync" });
    Plug::add_to_linker::<State, HasSelf<State>>(&mut linker, |s| s)?;

    let mut store = Store::new(
        &engine,
        State {
            wasi: WasiCtxBuilder::new().inherit_stdout().inherit_stderr().build(),
            table: ResourceTable::new(),
        },
    );
    store.set_epoch_deadline(u64::MAX);
    let plug = drive.block_on(Plug::instantiate_async(&mut store, &component, &linker))?;

    let t = Instant::now();
    let res = drive.block_on(store.run_concurrent(async |accessor| {
        let work = async {
            let t = Instant::now();
            let r = plug.call_work(accessor, 300).await;
            println!("  work(300ms) finished after {:?} -> {r:?}", t.elapsed());
            r
        };
        let probe = async {
            for i in 0..5u32 {
                let t2 = Instant::now();
                let r = plug.call_ping(accessor).await;
                println!("  ping #{i} while work is waiting -> {r:?} in {:?}", t2.elapsed());
                let (tx, rx) = futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(50));
                    let _ = tx.send(());
                });
                let _ = rx.await;
            }
        };
        let (w, ()) = futures::future::join(work, probe).await;
        w
    }))?;
    println!("total {:?}, work = {res:?}", t.elapsed());

    // Does a WASI 0.2 blocking pollable inside a concurrent task still hold the
    // whole store? add_to_linker_sync makes `pollable.block` a plain sync import.
    println!("\np2 blocking pollable inside a concurrent task");
    let t0 = Instant::now();
    drive.block_on(store.run_concurrent(async |accessor| {
        let waiting = async {
            let t = Instant::now();
            let r = plug.call_p2_wait(accessor, 300).await;
            println!("  p2-wait(300ms) -> {:?} after {:?}", r.is_ok(), t.elapsed());
        };
        let probe = async {
            for i in 0..5u32 {
                let r = plug.call_ping(accessor).await;
                println!("  ping #{i} during p2-wait -> {:?} at t+{:?}", r.is_ok(), t0.elapsed());
                let (tx, rx) = futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(50));
                    let _ = tx.send(());
                });
                let _ = rx.await;
            }
        };
        futures::future::join(waiting, probe).await;
    }))?;
    println!("  p2-wait section total {:?}", t0.elapsed());

    // Cancellation: drop the in-flight call and see whether the instance
    // survives and can still be called.
    println!("\ncancellation: drop an in-flight guest task");
    let t = Instant::now();
    let r = drive.block_on(store.run_concurrent(async |accessor| {
        let mut work = std::pin::pin!(plug.call_work(accessor, 5_000));
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        let polled = std::future::Future::poll(work.as_mut(), &mut cx);
        println!("  first poll of work(5s): {:?}", polled.is_pending());
        drop(work); // cancel
        let after = plug.call_ping(accessor).await;
        println!("  ping right after cancelling: {after:?}");
        after
    }))?;
    println!("  cancel+ping took {:?} -> {r:?}", t.elapsed());

    // Cancellation semantics: does dropping the future STOP the guest task?
    println!("\ncancellation semantics: does the dropped task keep running?");
    let t = Instant::now();
    drive.block_on(store.run_concurrent(async |accessor| {
        let mut work = std::pin::pin!(plug.call_work_then_done(accessor, 1_000, 42));
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        let _ = std::future::Future::poll(work.as_mut(), &mut cx);
        drop(work);
        println!("  dropped work-then-done(1s) at t+{:?}; host sleep dropped so far: {}", t.elapsed(), SLEEP_DROPPED.load(std::sync::atomic::Ordering::SeqCst));
        // keep the store's event loop alive for 2.5 s by issuing pings
        for _ in 0..5 {
            let (tx, rx) = futures::channel::oneshot::channel();
            std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(500)); let _ = tx.send(()); });
            let _ = rx.await;
            let _ = plug.call_ping(accessor).await;
            println!("  t+{:?}: done() calls = {}, host sleep futures dropped = {}", t.elapsed(), DONE_COUNT.load(std::sync::atomic::Ordering::SeqCst), SLEEP_DROPPED.load(std::sync::atomic::Ordering::SeqCst));
        }
    }))?;

    // Epoch interruption while a guest task is running pure compute.
    println!("\nepoch under concurrency");
    store.set_epoch_deadline(5);
    let e2 = engine.clone();
    std::thread::spawn(move || {
        for _ in 0..1000 {
            std::thread::sleep(Duration::from_millis(10));
            e2.increment_epoch();
        }
    });
    let t = Instant::now();
    let r = drive.block_on(store.run_concurrent(async |accessor| {
        plug.call_spin(accessor, 20_000_000_000).await
    }));
    println!("  spin under epoch: {:?} after {:?}", r.map(|x| x.map(|_| "finished")), t.elapsed());
    Ok(())
}
