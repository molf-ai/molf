// Spike: is a plugin viable as a plain long-lived program driven by ONE
// duplex channel, hosted by a SYNCHRONOUS wasmtime (no fibers, no async
// runtime, one OS thread per instance)?
//
// Questions:
//   T1 cost of one round trip through the channel
//   T2 can the host kill a guest parked in a blocking import (mailbox empty)
//   T3 ... parked in a long blocking host operation
//   T4 ... spinning in a counting loop (epoch), while an idle guest never traps
//   T5 do several instances of the same .wasm run in parallel on real threads
//   T6 cost of one more instance
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::p2::bindings::sync::Command;
use wasmtime_wasi::p2::pipe::MemoryOutputPipe;
use wasmtime_wasi::{FsPerms, WasiCtx, WasiCtxView, WasiView};

#[derive(Clone, Copy, PartialEq)]
enum Stop {
    No,
    Graceful, // channel closed: the guest sees an error and may exit cleanly
    Kill,     // supervisor kill: the import traps, the guest unwinds
}

struct MailState {
    inbox: VecDeque<String>,
    stop: Stop,
}

struct Mailbox {
    st: Mutex<MailState>,
    cv: Condvar,
    // Everything the guest sends leaves through here, so the host sees 100%
    // of what the plugin does without entering the guest.
    out: mpsc::Sender<String>,
}

impl Mailbox {
    fn post(&self, msg: &str) {
        self.st.lock().unwrap().inbox.push_back(msg.to_string());
        self.cv.notify_all();
    }
    fn stop(&self, how: Stop) {
        self.st.lock().unwrap().stop = how;
        self.cv.notify_all();
    }
}

struct Ctx {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
    mail: Arc<Mailbox>,
    // How many epoch ticks a guest may run wasm code before it is considered hung.
    budget: u64,
}

impl WasiView for Ctx {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

fn link(engine: &Engine) -> Result<Linker<Ctx>> {
    let mut linker = Linker::<Ctx>::new(engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    let mut inst = linker.instance("molf:spike/host@0.1.0")?;

    inst.func_wrap(
        "recv",
        |mut store: wasmtime::StoreContextMut<'_, Ctx>, (): ()| {
            let (mail, budget) = {
                let c = store.data();
                (c.mail.clone(), c.budget)
            };
            let mut st = mail.st.lock().unwrap();
            loop {
                if st.stop == Stop::Kill {
                    // A trap from a host import unwinds the whole guest.
                    return Err(wasmtime::Error::msg("killed by supervisor"));
                }
                if st.stop == Stop::Graceful {
                    // Re-arm before handing control back to wasm.
                    store.set_epoch_deadline(budget);
                    return Ok((Err::<String, String>("closed".into()),));
                }
                if let Some(m) = st.inbox.pop_front() {
                    store.set_epoch_deadline(budget);
                    return Ok((Ok(m),));
                }
                st = mail.cv.wait(st).unwrap();
            }
        },
    )?;

    inst.func_wrap(
        "send",
        |store: wasmtime::StoreContextMut<'_, Ctx>, (msg,): (String,)| {
            let _ = store.data().mail.out.send(msg);
            Ok(())
        },
    )?;

    inst.func_wrap(
        "blocking-sleep",
        |mut store: wasmtime::StoreContextMut<'_, Ctx>, (ms,): (u32,)| {
            let (mail, budget) = {
                let c = store.data();
                (c.mail.clone(), c.budget)
            };
            let deadline = Instant::now() + Duration::from_millis(ms as u64);
            let mut st = mail.st.lock().unwrap();
            loop {
                if st.stop == Stop::Kill {
                    return Err(wasmtime::Error::msg("killed by supervisor"));
                }
                let now = Instant::now();
                if now >= deadline {
                    store.set_epoch_deadline(budget);
                    return Ok((Ok::<(), String>(()),));
                }
                let (g, _) = mail.cv.wait_timeout(st, deadline - now).unwrap();
                st = g;
            }
        },
    )?;
    Ok(linker)
}

struct Handle {
    mail: Arc<Mailbox>,
    from_guest: mpsc::Receiver<String>,
    join: std::thread::JoinHandle<(Result<()>, String)>,
}

fn spawn(engine: &Engine, comp: &Component, dir: &std::path::Path, budget: u64) -> Result<Handle> {
    let (tx, rx) = mpsc::channel();
    let mail = Arc::new(Mailbox {
        st: Mutex::new(MailState { inbox: VecDeque::new(), stop: Stop::No }),
        cv: Condvar::new(),
        out: tx,
    });
    let stdout = MemoryOutputPipe::new(1 << 16);
    let mut b = WasiCtx::builder();
    b.stdout(stdout.clone()).stderr(stdout.clone());
    b.preopened_dir(dir, "/data", FsPerms::ReadWrite)?;
    let ctx = Ctx {
        wasi: b.build(),
        table: ResourceTable::new(),
        limits: StoreLimitsBuilder::new().memory_size(64 << 20).build(),
        mail: mail.clone(),
        budget,
    };
    let engine = engine.clone();
    let comp = comp.clone();
    let join = std::thread::spawn(move || {
        let linker = link(&engine).unwrap();
        let mut store = Store::new(&engine, ctx);
        store.limiter(|c| &mut c.limits);
        store.set_epoch_deadline(budget);
        let r = (|| -> Result<()> {
            let cmd = Command::instantiate(&mut store, &comp, &linker)?;
            let _ = cmd.wasi_cli_run().call_run(&mut store)?;
            Ok(())
        })();
        let log = String::from_utf8_lossy(&stdout.contents()).to_string();
        (r, log)
    });
    Ok(Handle { mail, from_guest: rx, join })
}

fn main() -> Result<()> {
    let mut cfg = Config::new();
    cfg.epoch_interruption(true);
    let engine = Engine::new(&cfg)?;
    let wasm = std::env::args().nth(1).expect("path to guest.wasm");
    let t = Instant::now();
    let comp = Component::from_file(&engine, &wasm)?;
    println!("compile: {:?}", t.elapsed());
    let dir = std::env::temp_dir().join("molf-free-spike-data");
    std::fs::create_dir_all(&dir)?;
    // 20 ms per tick; a guest may run wasm for 25 ticks (500 ms) between imports.
    let engine2 = engine.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(20));
            engine2.increment_epoch();
        }
    });

    // T6: cost of one instance, from spawn to first message handled.
    let t = Instant::now();
    let h = spawn(&engine, &comp, &dir, 25)?;
    h.mail.post("ping");
    assert_eq!(h.from_guest.recv()?, "pong");
    println!("T6 instance up + first round trip: {:?}", t.elapsed());

    // T1: cost of one round trip host -> guest -> host.
    for n in [1000usize, 20000] {
        let t = Instant::now();
        for _ in 0..n {
            h.mail.post("ping");
            assert_eq!(h.from_guest.recv()?, "pong");
        }
        let e = t.elapsed();
        println!("T1 {n} round trips: {:?} total, {:.3} us each", e, e.as_secs_f64() * 1e6 / n as f64);
    }

    // T1d: does frame size matter? Streaming container logs would push
    // kilobyte frames, not "ping".
    for sz in [256usize, 4096, 65536] {
        let payload = "x".repeat(sz);
        let n = 2000;
        let t = Instant::now();
        for _ in 0..n {
            h.mail.post(&payload);
            let r = h.from_guest.recv()?;
            assert_eq!(r.len(), sz + 5);
        }
        let e = t.elapsed();
        println!("T1d {n} round trips of {sz} B: {:.3} us each ({:.0} MB/s)", e.as_secs_f64() * 1e6 / n as f64, (sz * n) as f64 / e.as_secs_f64() / 1e6);
    }

    // WASI files still work from inside the long-lived main.
    h.mail.post("write /data/seen.txt");
    assert_eq!(h.from_guest.recv()?, "written");
    println!("T1b wasi file write from the loop: {}", std::fs::read_to_string(dir.join("seen.txt"))?);

    // Graceful close: the guest sees an error from recv and returns from main.
    h.mail.stop(Stop::Graceful);
    let (r, log) = h.join.join().unwrap();
    println!("T1c graceful exit: {:?}; guest log:\n---\n{}---", r.is_ok(), log);

    // T2: kill a guest parked in recv with an empty mailbox.
    let h = spawn(&engine, &comp, &dir, 25)?;
    h.mail.post("ping");
    h.from_guest.recv()?;
    std::thread::sleep(Duration::from_millis(50));
    let t = Instant::now();
    h.mail.stop(Stop::Kill);
    let (r, _) = h.join.join().unwrap();
    println!("T2 kill while parked in recv: {:?}, err = {}", t.elapsed(), r.is_err());

    // T3: kill a guest parked in a 30 s blocking host operation.
    let h = spawn(&engine, &comp, &dir, 25)?;
    h.mail.post("sleep 30000");
    std::thread::sleep(Duration::from_millis(100));
    let t = Instant::now();
    h.mail.stop(Stop::Kill);
    let (r, log) = h.join.join().unwrap();
    println!("T3 kill while parked in a blocking import: {:?}, err = {}, log = {:?}", t.elapsed(), r.is_err(), log.trim());

    // T4: a guest spinning in a counting loop is cut by the epoch; an idle
    // guest in the same configuration is not.
    let h = spawn(&engine, &comp, &dir, 25)?;
    h.mail.post("ping");
    h.from_guest.recv()?;
    let t = Instant::now();
    h.mail.post("spin");
    let (r, _) = h.join.join().unwrap();
    println!("T4 epoch cuts a counting loop after {:?}, err = {}", t.elapsed(), r.is_err());

    let h = spawn(&engine, &comp, &dir, 25)?;
    h.mail.post("ping");
    h.from_guest.recv()?;
    std::thread::sleep(Duration::from_secs(2)); // 100 ticks pass while idle
    h.mail.post("ping");
    let idle = h.from_guest.recv_timeout(Duration::from_secs(1));
    println!("T4b idle 2 s (100 ticks) then a message: {:?}", idle);
    h.mail.stop(Stop::Kill);
    let _ = h.join.join().unwrap();

    // T5: four instances of the same .wasm, four OS threads, real parallelism.
    let n = 20000usize;
    let t = Instant::now();
    let hs: Vec<Handle> = (0..4).map(|_| spawn(&engine, &comp, &dir, 25).unwrap()).collect();
    let t_up = t.elapsed();
    let t = Instant::now();
    let threads: Vec<_> = hs
        .into_iter()
        .map(|h| {
            std::thread::spawn(move || {
                for _ in 0..n {
                    h.mail.post("ping");
                    assert_eq!(h.from_guest.recv().unwrap(), "pong");
                }
                h
            })
        })
        .collect();
    let hs: Vec<Handle> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    let e = t.elapsed();
    println!("T5 4 instances up: {:?}; 4 x {n} round trips in parallel: {:?} ({:.3} us each)", t_up, e, e.as_secs_f64() * 1e6 / n as f64);
    for h in hs {
        h.mail.stop(Stop::Kill);
        let _ = h.join.join().unwrap();
    }
    // T7: what does an idle instance cost? 32 parked plugins.
    let rss = |label: &str| {
        let st = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = st.lines().find(|l| l.starts_with("VmRSS")).unwrap().to_string();
        println!("T7 {label}: {}", line.trim());
    };
    rss("before 32 instances");
    let t = Instant::now();
    let hs: Vec<Handle> = (0..32).map(|_| spawn(&engine, &comp, &dir, 25).unwrap()).collect();
    for h in &hs {
        h.mail.post("ping");
    }
    for h in &hs {
        assert_eq!(h.from_guest.recv()?, "pong");
    }
    println!("T7 32 instances up and answering: {:?}", t.elapsed());
    std::thread::sleep(Duration::from_millis(200));
    rss("with 32 idle instances");
    let t = Instant::now();
    for h in &hs {
        h.mail.stop(Stop::Kill);
    }
    for h in hs {
        let _ = h.join.join().unwrap();
    }
    println!("T7 all 32 killed and joined: {:?}", t.elapsed());
    rss("after teardown");

    Ok(())
}
