// Spike: does a host-side supervisor actually SEE a viscous plugin, and what
// does it cost? Builds on vspike2 (the blind spot) and free-spike (the kills).
//
// Two candidate instruments, both host-side, measured against the same guest:
//   W  "mail wait"  — how long a message sat in the mailbox before the guest
//                     took it. Needs no cooperation from the guest at all.
//   P  "ping RTT"   — a synthetic empty frame on the priority lane; the SDK
//                     answers it inside recv, the author never sees it.
//
// Questions:
//   Q1 does the priority lane really put a click ahead of a stream backlog?
//   Q2 what do W and P read while the guest honestly burns N ms per message?
//   Q3 what do they read while the guest is idle (must be ~0, no false alarm)?
//   Q4 what do they read on a runaway loop, and how does that race the epoch?
//   Q5 what does the supervisor itself cost per second?
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, ResourceLimiter, Store};

/// A memory ceiling that belongs to the PLUGIN, not to the store: every
/// instance of the same plugin (the main one and any actors) adds to the same
/// counter, so a second instance cannot be used to walk around the limit.
struct PluginLimits {
    used: Arc<AtomicU64>,
    cap: u64,
}

impl ResourceLimiter for PluginLimits {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _max: Option<usize>,
    ) -> std::result::Result<bool, wasmtime::Error> {
        let delta = (desired - current) as u64;
        let prev = self.used.fetch_add(delta, Ordering::SeqCst);
        if prev + delta > self.cap {
            self.used.fetch_sub(delta, Ordering::SeqCst);
            return Ok(false);
        }
        Ok(true)
    }
    fn table_growing(
        &mut self,
        _c: usize,
        _d: usize,
        _m: Option<usize>,
    ) -> std::result::Result<bool, wasmtime::Error> {
        Ok(true)
    }
}
use wasmtime_wasi::p2::bindings::sync::Command;
use wasmtime_wasi::p2::pipe::MemoryOutputPipe;
use wasmtime_wasi::{FsPerms, WasiCtx, WasiCtxView, WasiView};

#[derive(Clone, Copy, PartialEq)]
enum Stop {
    No,
    Graceful,
    Kill,
    // Soft: the blocking import returns Err instead of trapping, so the guest
    // unwinds its own `?` and stays alive.
    Interrupt,
}

struct MailState {
    hi: VecDeque<(Instant, String)>, // priority lane: input, ping, lifecycle
    lo: VecDeque<(Instant, String)>, // bulk lane: stream frames
    stop: Stop,
}

#[derive(Default)]
struct Stats {
    // Every observation the supervisor could make, kept raw so percentiles
    // are honest rather than an average hiding a stall.
    wait_hi_us: Vec<u64>,
    wait_lo_us: Vec<u64>,
    ping_us: Vec<u64>,
    dropped_input: u64,
    // Total time the guest spent inside guest code, accumulated by the same
    // two clock reads the imports already make.
    in_guest_us: u64,
}

struct Mailbox {
    st: Mutex<MailState>,
    cv: Condvar,
    out: mpsc::Sender<String>,
    stats: Mutex<Stats>,
    // Set while a ping is outstanding, so the supervisor can report "no answer
    // for X ms" without waiting for the answer that may never come.
    ping_sent_at: Mutex<Option<(u64, Instant)>>,
    // The guest is inside guest code (not parked in recv) since this instant.
    // Written by the host from inside the imports, so it costs nothing extra.
    in_guest_since: Mutex<Option<Instant>>,
    recv_calls: AtomicU64,
    // How many times the epoch deadline was reached without the guest coming
    // back to us: the "wedged" instrument, read by the supervisor.
    wedged: AtomicU64,
    backpressure: AtomicBool,
    interrupt: AtomicBool,
}

impl Mailbox {
    fn post_lo(&self, msg: &str) {
        let mut st = self.st.lock().unwrap();
        st.lo.push_back((Instant::now(), msg.to_string()));
        self.cv.notify_all();
    }
    fn post_hi(&self, msg: &str) {
        let mut st = self.st.lock().unwrap();
        st.hi.push_back((Instant::now(), msg.to_string()));
        self.cv.notify_all();
    }
    // Input under back-pressure: nothing is queued, only counted.
    fn post_input(&self, msg: &str) {
        if self.backpressure.load(Ordering::Relaxed) {
            self.stats.lock().unwrap().dropped_input += 1;
            return;
        }
        self.post_hi(msg);
    }
    fn stop(&self, how: Stop) {
        self.st.lock().unwrap().stop = how;
        self.cv.notify_all();
    }
    fn queued(&self) -> (usize, usize) {
        let st = self.st.lock().unwrap();
        (st.hi.len(), st.lo.len())
    }
}

struct Ctx {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: PluginLimits,
    mail: Arc<Mailbox>,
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

    inst.func_wrap("recv", |mut store: wasmtime::StoreContextMut<'_, Ctx>, (): ()| {
        let (mail, budget) = {
            let c = store.data();
            (c.mail.clone(), c.budget)
        };
        mail.recv_calls.fetch_add(1, Ordering::Relaxed);
        // The guest just left guest code: close the "in guest" window.
        if let Some(t) = mail.in_guest_since.lock().unwrap().take() {
            mail.stats.lock().unwrap().in_guest_us += t.elapsed().as_micros() as u64;
        }
        let mut st = mail.st.lock().unwrap();
        loop {
            if st.stop == Stop::Kill {
                return Err(wasmtime::Error::msg("killed by supervisor"));
            }
            if st.stop == Stop::Graceful {
                store.set_epoch_deadline(budget);
                return Ok((Err::<String, String>("closed".into()),));
            }
            let hi = !st.hi.is_empty();
            let picked = st.hi.pop_front().or_else(|| st.lo.pop_front());
            if let Some((posted, m)) = picked {
                let waited = posted.elapsed().as_micros() as u64;
                {
                    let mut s = mail.stats.lock().unwrap();
                    if hi { s.wait_hi_us.push(waited) } else { s.wait_lo_us.push(waited) }
                }
                store.set_epoch_deadline(budget);
                *mail.in_guest_since.lock().unwrap() = Some(Instant::now());
                return Ok((Ok(m),));
            }
            st = mail.cv.wait(st).unwrap();
        }
    })?;

    inst.func_wrap("send", |store: wasmtime::StoreContextMut<'_, Ctx>, (msg,): (String,)| {
        let mail = store.data().mail.clone();
        if let Some(rest) = msg.strip_prefix("pong ") {
            let id: u64 = rest.trim().parse().unwrap_or(0);
            let mut slot = mail.ping_sent_at.lock().unwrap();
            if let Some((sent_id, at)) = *slot {
                if sent_id == id {
                    mail.stats.lock().unwrap().ping_us.push(at.elapsed().as_micros() as u64);
                    *slot = None;
                }
            }
        }
        let _ = mail.out.send(msg);
        Ok(())
    })?;

    inst.func_wrap("blocking-sleep", |mut store: wasmtime::StoreContextMut<'_, Ctx>, (ms,): (u32,)| {
        let (mail, budget) = {
            let c = store.data();
            (c.mail.clone(), c.budget)
        };
        if let Some(t) = mail.in_guest_since.lock().unwrap().take() {
            mail.stats.lock().unwrap().in_guest_us += t.elapsed().as_micros() as u64;
        }
        let deadline = Instant::now() + Duration::from_millis(ms as u64);
        let mut st = mail.st.lock().unwrap();
        loop {
            if st.stop == Stop::Kill {
                return Err(wasmtime::Error::msg("killed by supervisor"));
            }
            if mail.interrupt.swap(false, Ordering::Relaxed) {
                store.set_epoch_deadline(budget);
                *mail.in_guest_since.lock().unwrap() = Some(Instant::now());
                return Ok((Err::<(), String>("interrupted".into()),));
            }
            let now = Instant::now();
            if now >= deadline {
                store.set_epoch_deadline(budget);
                *mail.in_guest_since.lock().unwrap() = Some(Instant::now());
                return Ok((Ok::<(), String>(()),));
            }
            let (g, _) = mail.cv.wait_timeout(st, deadline - now).unwrap();
            st = g;
        }
    })?;
    Ok(linker)
}

struct Handle {
    mail: Arc<Mailbox>,
    from_guest: mpsc::Receiver<String>,
    join: std::thread::JoinHandle<(Result<()>, String)>,
}

fn spawn(engine: &Engine, comp: &Component, dir: &std::path::Path, budget: u64) -> Result<Handle> {
    spawn_capped(engine, comp, dir, budget, Arc::new(AtomicU64::new(0)), 64 << 20, 0)
}

fn spawn_capped(
    engine: &Engine,
    comp: &Component,
    dir: &std::path::Path,
    budget: u64,
    used: Arc<AtomicU64>,
    cap: u64,
    // How many extra budgets the guest gets after the first deadline before
    // the host gives up and traps. 0 = trap at the first deadline.
    grace: u64,
) -> Result<Handle> {
    let (tx, rx) = mpsc::channel();
    let mail = Arc::new(Mailbox {
        st: Mutex::new(MailState { hi: VecDeque::new(), lo: VecDeque::new(), stop: Stop::No }),
        cv: Condvar::new(),
        out: tx,
        stats: Mutex::new(Stats::default()),
        ping_sent_at: Mutex::new(None),
        in_guest_since: Mutex::new(None),
        recv_calls: AtomicU64::new(0),
        wedged: AtomicU64::new(0),
        backpressure: AtomicBool::new(false),
        interrupt: AtomicBool::new(false),
    });
    let stdout = MemoryOutputPipe::new(1 << 16);
    let mut b = WasiCtx::builder();
    b.stdout(stdout.clone()).stderr(stdout.clone());
    b.preopened_dir(dir, "/data", FsPerms::ReadWrite)?;
    let ctx = Ctx {
        wasi: b.build(),
        table: ResourceTable::new(),
        limits: PluginLimits { used, cap },
        mail: mail.clone(),
        budget,
    };
    let engine = engine.clone();
    let comp = comp.clone();
    let mail_for_cb = mail.clone();
    let join = std::thread::spawn(move || {
        let linker = link(&engine).unwrap();
        let mut store = Store::new(&engine, ctx);
        store.limiter(|c| &mut c.limits);
        store.set_epoch_deadline(budget);
        if grace > 0 {
            let mail2 = mail_for_cb.clone();
            store.epoch_deadline_callback(move |_ctx| {
                // The guest has been in wasm code for a whole budget without
                // coming back. Record it and let it run on: this is a report,
                // not yet a verdict.
                let n = mail2.wedged.fetch_add(1, Ordering::SeqCst) + 1;
                if n > grace {
                    Ok(wasmtime::UpdateDeadline::Interrupt)
                } else {
                    Ok(wasmtime::UpdateDeadline::Continue(budget))
                }
            });
        }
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

fn pct(v: &mut Vec<u64>, p: f64) -> u64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    let i = ((v.len() as f64 - 1.0) * p).round() as usize;
    v[i]
}

fn drain(h: &Handle) {
    while h.from_guest.try_recv().is_ok() {}
}

/// The supervisor thread: one ping every `every_ms` on the priority lane,
/// plus the two numbers a supervisor can read without the guest's help.
fn supervisor(
    mail: Arc<Mailbox>,
    every_ms: u64,
    run_for: Duration,
    label: &str,
) -> (Vec<u64>, u64, Duration) {
    let t0 = Instant::now();
    let mut id = 0u64;
    let mut worst_outstanding = 0u64;
    let mut cpu = Duration::ZERO;
    while t0.elapsed() < run_for {
        let tick = Instant::now();
        // One probe.
        {
            let mut slot = mail.ping_sent_at.lock().unwrap();
            if slot.is_none() {
                id += 1;
                *slot = Some((id, Instant::now()));
                drop(slot);
                mail.post_hi(&format!("ping {id}"));
            } else if let Some((_, at)) = *slot {
                // Still unanswered: this is the number shown to the человек.
                let out = at.elapsed().as_millis() as u64;
                worst_outstanding = worst_outstanding.max(out);
            }
        }
        // Back-pressure decision, exactly the rule under discussion: no read of
        // the mail for 200 ms => dim the panels and stop queueing input.
        let stuck = mail.in_guest_since.lock().unwrap().map(|t| t.elapsed()).unwrap_or_default();
        mail.backpressure.store(stuck > Duration::from_millis(200), Ordering::Relaxed);
        cpu += tick.elapsed();
        std::thread::sleep(Duration::from_millis(every_ms));
    }
    let pings = mail.stats.lock().unwrap().ping_us.clone();
    let _ = label;
    (pings, worst_outstanding, cpu)
}

fn main() -> Result<()> {
    let mut cfg = Config::new();
    cfg.epoch_interruption(true);
    let engine = Engine::new(&cfg)?;
    let wasm = std::env::args().nth(1).expect("path to guest.wasm");
    let comp = Component::from_file(&engine, &wasm)?;
    let dir = std::env::temp_dir().join("molf-supspike-data");
    std::fs::create_dir_all(&dir)?;
    let engine2 = engine.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(20));
        engine2.increment_epoch();
    });

    // Q3. Idle plugin: the instrument must not cry wolf.
    {
        let h = spawn(&engine, &comp, &dir, 25)?;
        h.mail.post_hi("ping 0");
        let _ = h.from_guest.recv()?;
        h.mail.stats.lock().unwrap().ping_us.clear();
        h.mail.stats.lock().unwrap().wait_hi_us.clear();
        let (mut pings, worst, cpu) =
            supervisor(h.mail.clone(), 250, Duration::from_secs(3), "idle");
        drain(&h);
        println!(
            "Q3 idle 3 s, ping every 250 ms: n={}, p50={} us, p95={} us, max={} us, worst unanswered={} ms, supervisor cpu={:?}",
            pings.len(),
            pct(&mut pings, 0.5),
            pct(&mut pings, 0.95),
            pct(&mut pings, 1.0),
            worst,
            cpu
        );
        h.mail.stop(Stop::Graceful);
        let _ = h.join.join();
    }

    // Q1/Q2. Honestly busy guest: a backlog of stream frames on the bulk lane,
    // a click on the priority lane, pings throughout.
    for burn_ms in [20u64, 50, 200, 450] {
        let h = spawn(&engine, &comp, &dir, 25)?;
        h.mail.post_hi("ping 0");
        let _ = h.from_guest.recv()?;
        {
            let mut s = h.mail.stats.lock().unwrap();
            s.ping_us.clear();
            s.wait_hi_us.clear();
            s.wait_lo_us.clear();
            s.dropped_input = 0;
            s.in_guest_us = 0;
        }
        // 40 stream frames of work waiting in the bulk lane.
        for _ in 0..40 {
            h.mail.post_lo(&format!("burn {burn_ms}"));
        }
        let mail = h.mail.clone();
        let sup = std::thread::spawn(move || supervisor(mail, 250, Duration::from_secs(4), "burn"));
        // A человек clicking three times a second while the plugin chews.
        let mail2 = h.mail.clone();
        let clicks = std::thread::spawn(move || {
            let t = Instant::now();
            let mut sent = 0u64;
            while t.elapsed() < Duration::from_secs(4) {
                mail2.post_input("click");
                sent += 1;
                std::thread::sleep(Duration::from_millis(333));
            }
            sent
        });
        let (mut pings, worst, _cpu) = sup.join().unwrap();
        let offered = clicks.join().unwrap();
        let (hi, lo) = h.mail.queued();
        let (mut wait_hi, mut wait_lo, dropped, in_guest) = {
            let s = h.mail.stats.lock().unwrap();
            (s.wait_hi_us.clone(), s.wait_lo_us.clone(), s.dropped_input, s.in_guest_us)
        };
        println!(
            "Q1/Q2 burn {burn_ms} ms/frame, 4 s: ping p50={} ms p95={} ms max={} ms (n={}), worst unanswered={} ms | hi-lane wait p95={} ms max={} ms | lo-lane wait p95={} ms max={} ms | clicks offered={} dropped={} | queue hi={} lo={} | cpu share={} % | trapped={}",
            pct(&mut pings, 0.5) / 1000,
            pct(&mut pings, 0.95) / 1000,
            pct(&mut pings, 1.0) / 1000,
            pings.len(),
            worst,
            pct(&mut wait_hi, 0.95) / 1000,
            pct(&mut wait_hi, 1.0) / 1000,
            pct(&mut wait_lo, 0.95) / 1000,
            pct(&mut wait_lo, 1.0) / 1000,
            offered,
            dropped,
            hi,
            lo,
            in_guest / 40_000,
            h.join.is_finished()
        );
        h.mail.stop(Stop::Kill);
        let _ = h.join.join();
    }

    // Q4. Runaway loop: what the supervisor reads, and who fires first —
    // the ping threshold or the epoch.
    {
        let h = spawn(&engine, &comp, &dir, 25)?;
        h.mail.post_hi("ping 0");
        let _ = h.from_guest.recv()?;
        h.mail.stats.lock().unwrap().ping_us.clear();
        let t = Instant::now();
        h.mail.post_hi("spin");
        // Probe while it burns; the epoch has a 500 ms budget.
        let mut first_seen_unanswered = None;
        loop {
            if h.join.is_finished() {
                break;
            }
            {
                let mut slot = h.mail.ping_sent_at.lock().unwrap();
                if slot.is_none() {
                    *slot = Some((99, Instant::now()));
                    drop(slot);
                    h.mail.post_hi("ping 99");
                } else if let Some((_, at)) = *slot {
                    if at.elapsed() > Duration::from_millis(300) && first_seen_unanswered.is_none()
                    {
                        first_seen_unanswered = Some(t.elapsed());
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
            if t.elapsed() > Duration::from_secs(3) {
                break;
            }
        }
        let (r, _log) = h.join.join().unwrap();
        println!(
            "Q4 runaway loop: ping unanswered for 300 ms at {:?}; epoch trap at {:?}; trap = {}",
            first_seen_unanswered,
            t.elapsed(),
            r.is_err()
        );
    }

    // Q6. The "interrupt this call" button, soft form: the blocking import
    // returns Err, the guest unwinds its own `?`, the instance survives.
    {
        let h = spawn(&engine, &comp, &dir, 25)?;
        h.mail.post_hi("ping 0");
        let _ = h.from_guest.recv()?;
        h.mail.post_hi("sleep 30000");
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        h.mail.interrupt.store(true, Ordering::Relaxed);
        h.mail.st.lock().unwrap();
        h.mail.cv.notify_all();
        let answer = h.from_guest.recv_timeout(Duration::from_secs(2));
        let soft = t.elapsed();
        // Still alive and still answering after the interrupt?
        h.mail.stats.lock().unwrap().ping_us.clear();
        h.mail.post_hi("ping 7");
        let after = h.from_guest.recv_timeout(Duration::from_secs(2));
        println!(
            "Q6 soft interrupt of a 30 s host call: {:?}, guest said {:?}; alive afterwards: {:?}; instance kept = {}",
            soft,
            answer,
            after,
            !h.join.is_finished()
        );
        h.mail.stop(Stop::Graceful);
        let _ = h.join.join();
    }

    // Q7. The guest that ignores the soft interrupt (goes straight back into
    // the same call): the escalation to a trap must still be cheap.
    {
        let h = spawn(&engine, &comp, &dir, 25)?;
        h.mail.post_hi("ping 0");
        let _ = h.from_guest.recv()?;
        h.mail.post_hi("stubborn 30000");
        std::thread::sleep(Duration::from_millis(50));
        h.mail.interrupt.store(true, Ordering::Relaxed);
        h.mail.cv.notify_all();
        std::thread::sleep(Duration::from_millis(100));
        let still_here = !h.join.is_finished();
        let t = Instant::now();
        h.mail.stop(Stop::Kill);
        let (r, _log) = h.join.join().unwrap();
        println!(
            "Q7 guest ignores the soft interrupt (still running = {}); escalation to a trap: {:?}, trap = {}",
            still_here,
            t.elapsed(),
            r.is_err()
        );
    }

    // Q8. A memory ceiling on the PLUGIN: two instances of the same .wasm share
    // one counter, so an actor cannot be used to walk around the limit.
    {
        let used = Arc::new(AtomicU64::new(0));
        let cap: u64 = 48 << 20;
        let a = spawn_capped(&engine, &comp, &dir, 25, used.clone(), cap, 0)?;
        let b = spawn_capped(&engine, &comp, &dir, 25, used.clone(), cap, 0)?;
        a.mail.post_hi("ping 0");
        let _ = a.from_guest.recv()?;
        b.mail.post_hi("ping 0");
        let _ = b.from_guest.recv()?;
        let base = used.load(Ordering::SeqCst);
        a.mail.post_hi("alloc 24");
        let ra = a.from_guest.recv_timeout(Duration::from_secs(5));
        let after_a = used.load(Ordering::SeqCst);
        b.mail.post_hi("alloc 24");
        let rb = b.from_guest.recv_timeout(Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(100));
        println!(
            "Q8 shared cap {} MB, two instances: base {} KB; first asked 24 MB -> {:?} (used {} KB); second asked 24 MB -> {:?}; second instance dead = {}, first still answering = {:?}",
            cap >> 20,
            base >> 10,
            ra,
            after_a >> 10,
            rb,
            b.join.is_finished(),
            { a.mail.post_hi("ping 8"); a.from_guest.recv_timeout(Duration::from_secs(2)) }
        );
        a.mail.stop(Stop::Kill);
        b.mail.stop(Stop::Kill);
        let _ = a.join.join();
        let _ = b.join.join();
    }

    // Q9. The epoch as an instrument rather than an executioner: the deadline
    // callback reports "wedged" and extends the budget; the trap comes only
    // when the grace is used up.
    {
        let h = spawn_capped(
            &engine,
            &comp,
            &dir,
            25,
            Arc::new(AtomicU64::new(0)),
            64 << 20,
            3, // three extra budgets = report at 0,5 s, trap at 2 s
        )?;
        h.mail.post_hi("ping 0");
        let _ = h.from_guest.recv()?;
        let t = Instant::now();
        h.mail.post_hi("spin");
        let mut first_report = None;
        while !h.join.is_finished() && t.elapsed() < Duration::from_secs(5) {
            if first_report.is_none() && h.mail.wedged.load(Ordering::SeqCst) > 0 {
                first_report = Some(t.elapsed());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let (r, _log) = h.join.join().unwrap();
        println!(
            "Q9 epoch callback (sync host): first \"wedged\" report at {:?}, deadlines seen = {}, trap at {:?}, trap = {}",
            first_report,
            h.mail.wedged.load(Ordering::SeqCst),
            t.elapsed(),
            r.is_err()
        );
    }

    // Q5. What the supervisor costs when it watches a busy plugin: the ping is
    // an ordinary frame, so the answer is one round trip per probe.
    {
        let h = spawn(&engine, &comp, &dir, 25)?;
        h.mail.post_hi("ping 0");
        let _ = h.from_guest.recv()?;
        let n = 2000;
        let t = Instant::now();
        for i in 0..n {
            h.mail.post_hi(&format!("ping {}", i + 1));
            let _ = h.from_guest.recv()?;
        }
        println!(
            "Q5 ping round trip on an idle guest: {:?} each ({} probes)",
            t.elapsed() / n as u32,
            n
        );
        h.mail.stop(Stop::Graceful);
        let _ = h.join.join();
    }
    Ok(())
}
