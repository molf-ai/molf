//! What does "the guest waits" cost, and who is blocked while it waits?
use anyhow::Result;
use futures::channel::oneshot;
use futures::executor::block_on;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    host_calls: Arc<AtomicU64>,
}
impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

/// A timer built the way molf's daemon would build one today: a thread and a channel.
fn timer(ms: u64) -> impl Future<Output = ()> + Send {
    let (tx, rx) = oneshot::channel::<()>();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(ms));
        let _ = tx.send(());
    });
    async move {
        let _ = rx.await;
    }
}

fn engine() -> Result<Engine> {
    let mut config = Config::new();
    config.epoch_interruption(true);
    Ok(Engine::new(&config)?)
}

fn store(engine: &Engine) -> Store<State> {
    let mut store = Store::new(
        engine,
        State {
            wasi: WasiCtxBuilder::new().build(),
            table: ResourceTable::new(),
            host_calls: Arc::new(AtomicU64::new(0)),
        },
    );
    store.set_epoch_deadline(1 << 40);
    store
}

fn linker(engine: &Engine) -> Result<Linker<State>> {
    let mut linker = Linker::<State>::new(engine);
    wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
    let mut inst = linker.instance("molf:waitprobe/host@0.1.0")?;
    // Sync host function: it blocks the OS thread that is running wasm.
    inst.func_wrap("sleep-blocking", |_store, (ms,): (u32,)| {
        let t = thread::current().id();
        eprintln!("      [sleep-blocking on {t:?}]");
        thread::sleep(Duration::from_millis(ms as u64));
        Ok((ms,))
    })?;
    // Async host function: the guest's stack is parked on a fiber, the thread is free.
    inst.func_wrap_async("sleep-async", |_store, (ms,): (u32,)| {
        Box::new(async move {
            let t = thread::current().id();
            eprintln!("      [sleep-async enter on {t:?}]");
            timer(ms as u64).await;
            eprintln!("      [sleep-async leave on {:?}]", thread::current().id());
            Ok((ms,))
        })
    })?;
    Ok(linker)
}

struct Run {
    store: Store<State>,
    handle: wasmtime::component::TypedFunc<(u32, u32), (u32,)>,
}

fn instantiate(engine: &Engine, linker: &Linker<State>, component: &Component) -> Result<Run> {
    let mut store = store(engine);
    let instance = block_on(linker.instantiate_async(&mut store, component))?;
    let handle = instance.get_typed_func::<(u32, u32), (u32,)>(&mut store, "handle")?;
    Ok(Run { store, handle })
}

/// Ten ticks of ten milliseconds each, on the same thread that drives wasm.
async fn ticker(ticks: &AtomicU64) {
    for _ in 0..10 {
        timer(10).await;
        ticks.fetch_add(1, Ordering::Relaxed);
    }
}

fn main() -> Result<()> {
    let path = std::env::args().nth(1).expect("usage: host <plugin.wasm>");
    let engine = engine()?;
    let bytes = std::fs::read(&path)?;
    let component = Component::new(&engine, &bytes)?;
    let linker = linker(&engine)?;
    eprintln!("main thread: {:?}", thread::current().id());

    // 1. Blocking host import: the thread driving wasm is stuck inside the import.
    {
        let mut run = instantiate(&engine, &linker, &component)?;
        let ticks = AtomicU64::new(0);
        let start = Instant::now();
        let (r, _) = block_on(futures::future::join(
            run.handle.call_async(&mut run.store, (0, 100)),
            ticker(&ticks),
        ));
        r?;
        println!(
            "1. sync import,  guest waits 100ms, host wants 100ms of ticks -> {:?}, ticks {}",
            start.elapsed(),
            ticks.load(Ordering::Relaxed)
        );
    }

    // 2. Async host import: the guest's stack is parked, the thread keeps working.
    {
        let mut run = instantiate(&engine, &linker, &component)?;
        let ticks = AtomicU64::new(0);
        let start = Instant::now();
        let (r, _) = block_on(futures::future::join(
            run.handle.call_async(&mut run.store, (1, 100)),
            ticker(&ticks),
        ));
        r?;
        println!(
            "2. async import, guest waits 100ms, host wants 100ms of ticks -> {:?}, ticks {}",
            start.elapsed(),
            ticks.load(Ordering::Relaxed)
        );
    }

    // 3. Epoch against a spinning guest: the case epochs were built for.
    {
        let mut run = instantiate(&engine, &linker, &component)?;
        run.store.set_epoch_deadline(1);
        let e = engine.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            e.increment_epoch();
        });
        let start = Instant::now();
        let r = block_on(run.handle.call_async(&mut run.store, (2, 0)));
        println!(
            "3. epoch vs spinning guest        -> {:?}, {}",
            start.elapsed(),
            short(&r)
        );
    }

    // 4. Epoch while the guest is parked inside an async host import.
    {
        let mut run = instantiate(&engine, &linker, &component)?;
        run.store.set_epoch_deadline(1);
        let e = engine.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            e.increment_epoch();
        });
        let start = Instant::now();
        let r = block_on(run.handle.call_async(&mut run.store, (3, 500)));
        println!(
            "4. epoch vs guest parked in async import (500ms), then wasm -> {:?}, {}",
            start.elapsed(),
            short(&r)
        );
    }

    // 5. Epoch while the guest is inside a blocking host import.
    {
        let mut run = instantiate(&engine, &linker, &component)?;
        run.store.set_epoch_deadline(1);
        let e = engine.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            e.increment_epoch();
        });
        let start = Instant::now();
        let r = block_on(run.handle.call_async(&mut run.store, (0, 500)));
        println!(
            "5. epoch vs guest inside sync import (500ms), no wasm after -> {:?}, {}",
            start.elapsed(),
            short(&r)
        );
    }

    // 6. Drop the future mid-wait: is that a cancellation, and does the store survive?
    {
        let mut run = instantiate(&engine, &linker, &component)?;
        let start = Instant::now();
        let dropped = block_on(async {
            let call = run.handle.call_async(&mut run.store, (1, 500));
            futures::pin_mut!(call);
            match futures::future::select(call, Box::pin(timer(50))).await {
                futures::future::Either::Left((r, _)) => format!("finished: {}", short(&r)),
                futures::future::Either::Right((_, _call)) => "dropped".to_string(),
            }
        });
        println!("6. dropped call_async future at 50ms -> {:?}, {dropped}", start.elapsed());
        let again = Instant::now();
        let r = block_on(run.handle.call_async(&mut run.store, (1, 5)));
        println!("   reuse of the same store after the drop -> {:?}, {}", again.elapsed(), short(&r));
    }

    // 6b. The same deadline against a guest inside a SYNC host import: the executor
    // itself is stuck inside `poll`, so there is nobody left to enforce the deadline.
    {
        let mut run = instantiate(&engine, &linker, &component)?;
        let start = Instant::now();
        let outcome = block_on(async {
            let call = run.handle.call_async(&mut run.store, (0, 500));
            futures::pin_mut!(call);
            match futures::future::select(call, Box::pin(timer(50))).await {
                futures::future::Either::Left((r, _)) => format!("finished: {}", short(&r)),
                futures::future::Either::Right((_, _call)) => "dropped".to_string(),
            }
        });
        println!("6b. same 50ms deadline, guest in SYNC import -> {:?}, {outcome}", start.elapsed());
    }

    // 6c. Re-instantiating after a kill.
    {
        let start = Instant::now();
        let _ = instantiate(&engine, &linker, &component)?;
        println!("6c. fresh instance after a kill -> {:?}", start.elapsed());
    }

    // 7. Twenty plugins, each with its own Store, each waiting 100 ms, one OS thread.
    {
        let mut runs = Vec::new();
        for _ in 0..20 {
            runs.push(instantiate(&engine, &linker, &component)?);
        }
        let idle = rss_kb();
        let sampled = Arc::new(AtomicU64::new(0));
        let s2 = sampled.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            s2.store(rss_kb(), Ordering::Relaxed);
        });
        let start = Instant::now();
        block_on(async {
            let calls = runs
                .iter_mut()
                .map(|r| r.handle.call_async(&mut r.store, (1, 100)))
                .collect::<Vec<_>>();
            futures::future::join_all(calls).await
        });
        println!(
            "7. 20 stores x 100ms wait on ONE thread -> {:?}; RSS idle {} kB, parked {} kB",
            start.elapsed(),
            idle,
            sampled.load(Ordering::Relaxed)
        );
    }

    // 8b. Twenty OS threads sleeping, for the same comparison.
    {
        let before = rss_kb();
        let mut hs = Vec::new();
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..20 {
            let tx = tx.clone();
            hs.push(thread::spawn(move || {
                let _ = tx.send(());
                thread::sleep(Duration::from_millis(120));
            }));
        }
        for _ in 0..20 {
            rx.recv().unwrap();
        }
        thread::sleep(Duration::from_millis(30));
        let during = rss_kb();
        for h in hs {
            h.join().unwrap();
        }
        println!("8b. 20 sleeping OS threads -> RSS before {before} kB, during {during} kB");
    }

    // 8. What an OS thread costs on this machine, for comparison.
    {
        let start = Instant::now();
        let mut hs = Vec::new();
        for _ in 0..1000 {
            hs.push(thread::spawn(|| {}));
        }
        for h in hs {
            h.join().unwrap();
        }
        println!("8. spawn+join 1000 OS threads -> {:?} ({:?} each)", start.elapsed(), start.elapsed() / 1000);
    }

    Ok(())
}

fn rss_kb() -> u64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    let pages: u64 = s.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
    pages * 4
}

fn short<T>(r: &std::result::Result<T, wasmtime::Error>) -> String {
    match r {
        Ok(_) => "ok".to_string(),
        Err(e) => {
            let s = format!("{e}");
            s.lines().next().unwrap_or("").to_string()
        }
    }
}
