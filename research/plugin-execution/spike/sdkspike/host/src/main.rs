//! A scripted host: posts letters into the plugin's mailbox and checks what
//! comes out. Synchronous wasmtime, one thread for the guest, no epochs: the
//! questions here are about the SDK, not supervision.
use anyhow::Result;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};
use wasmtime::component::{Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};
use wasmtime_wasi::p2::bindings::sync::Command;
use wasmtime_wasi::p2::pipe::MemoryOutputPipe;
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

wasmtime::component::bindgen!({ path: "../wit", world: "plugin", imports: { default: trappable } });
use molf::sdkspike::core::{Action, Host, Letter, Reply, Submit};

#[derive(Debug, Clone, PartialEq)]
enum Out {
    Run { seq: u64, program: String, args: Vec<String> },
    TimerAfter { ms: u32, tag: String },
    TimerCancel { tag: String },
    Dirty,
    Begin { view: u64, seq: u64 },
    Publish { view: u64, part: String, body: String },
    DropPart { view: u64, part: String },
    SetRoot { view: u64, part: String },
    Commit { view: u64, seq: u64 },
    Reject { view: u64, part: String, field: String, msg: String },
    Log(String),
}

struct MailState {
    inbox: VecDeque<Letter>,
    replies: HashMap<u64, Reply>,
    closed: bool,
    next_seq: u64,
}

struct Mailbox {
    st: Mutex<MailState>,
    cv: Condvar,
    out: mpsc::Sender<Out>,
}

impl Mailbox {
    fn post(&self, l: Letter) {
        self.st.lock().unwrap().inbox.push_back(l);
        self.cv.notify_all();
    }
    fn reply(&self, seq: u64, ok: bool, payload: &str) {
        let r = Reply { seq, ok, payload: payload.to_owned() };
        // Goes to both places: `wait-for` looks in `replies`, the loop reads the inbox.
        let mut st = self.st.lock().unwrap();
        st.replies.insert(seq, r.clone());
        st.inbox.push_back(Letter::Reply(r));
        self.cv.notify_all();
    }
}

struct Ctx {
    wasi: WasiCtx,
    table: ResourceTable,
    mail: Arc<Mailbox>,
}

impl WasiView for Ctx {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

impl Host for Ctx {
    fn wait(&mut self) -> wasmtime::Result<Letter> {
        let mut st = self.mail.st.lock().unwrap();
        loop {
            if st.closed {
                return Err(wasmtime::Error::msg("killed"));
            }
            if let Some(l) = st.inbox.pop_front() {
                return Ok(l);
            }
            st = self.mail.cv.wait(st).unwrap();
        }
    }
    fn wait_for(&mut self, seq: u64, deadline_ms: u32) -> wasmtime::Result<Option<Reply>> {
        let deadline = Instant::now() + Duration::from_millis(deadline_ms as u64);
        let mut st = self.mail.st.lock().unwrap();
        loop {
            if let Some(r) = st.replies.remove(&seq) {
                // The loop must not see it a second time.
                st.inbox.retain(|l| !matches!(l, Letter::Reply(x) if x.seq == seq));
                return Ok(Some(r));
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            let (g, _) = self.mail.cv.wait_timeout(st, deadline - now).unwrap();
            st = g;
        }
    }
    fn run(&mut self, program: String, args: Vec<String>) -> wasmtime::Result<u64> {
        let seq = {
            let mut st = self.mail.st.lock().unwrap();
            st.next_seq += 1;
            st.next_seq
        };
        let _ = self.mail.out.send(Out::Run { seq, program, args });
        Ok(seq)
    }
    fn timer_after(&mut self, ms: u32, tag: String) -> wasmtime::Result<()> {
        let _ = self.mail.out.send(Out::TimerAfter { ms, tag });
        Ok(())
    }
    fn timer_cancel(&mut self, tag: String) -> wasmtime::Result<()> {
        let _ = self.mail.out.send(Out::TimerCancel { tag });
        Ok(())
    }
    fn dirty(&mut self) -> wasmtime::Result<()> {
        let _ = self.mail.out.send(Out::Dirty);
        Ok(())
    }
    fn begin(&mut self, view: u64, seq: u64) -> wasmtime::Result<()> {
        let _ = self.mail.out.send(Out::Begin { view, seq });
        Ok(())
    }
    fn publish(&mut self, view: u64, part: String, body: String) -> wasmtime::Result<()> {
        let _ = self.mail.out.send(Out::Publish { view, part, body });
        Ok(())
    }
    fn drop_part(&mut self, view: u64, part: String) -> wasmtime::Result<()> {
        let _ = self.mail.out.send(Out::DropPart { view, part });
        Ok(())
    }
    fn set_root(&mut self, view: u64, part: String) -> wasmtime::Result<()> {
        let _ = self.mail.out.send(Out::SetRoot { view, part });
        Ok(())
    }
    fn commit(&mut self, view: u64, seq: u64) -> wasmtime::Result<()> {
        let _ = self.mail.out.send(Out::Commit { view, seq });
        Ok(())
    }
    fn reject(&mut self, view: u64, part: String, field: String, msg: String) -> wasmtime::Result<()> {
        let _ = self.mail.out.send(Out::Reject { view, part, field, msg });
        Ok(())
    }
    fn log(&mut self, msg: String) -> wasmtime::Result<()> {
        let _ = self.mail.out.send(Out::Log(msg));
        Ok(())
    }
}

struct Script {
    mail: Arc<Mailbox>,
    rx: mpsc::Receiver<Out>,
    failed: usize,
}

impl Script {
    fn next(&mut self) -> Option<Out> {
        self.rx.recv_timeout(Duration::from_millis(1500)).ok()
    }
    /// The next letter out of the guest must satisfy `pred`.
    fn expect(&mut self, what: &str, pred: impl Fn(&Out) -> bool) -> Option<Out> {
        match self.next() {
            Some(o) if pred(&o) => {
                println!("  ok   {what}: {o:?}");
                Some(o)
            }
            Some(o) => {
                println!("  FAIL {what}: got {o:?}");
                self.failed += 1;
                Some(o)
            }
            None => {
                println!("  FAIL {what}: nothing within 1.5 s");
                self.failed += 1;
                None
            }
        }
    }
    fn expect_run(&mut self, what: &str, args: &[&str]) -> Option<u64> {
        let o = self.expect(what, |o| matches!(o, Out::Run { args: a, .. } if a == args))?;
        match o {
            Out::Run { seq, .. } => Some(seq),
            _ => None,
        }
    }
    fn quiet(&mut self, what: &str, ms: u64) {
        match self.rx.recv_timeout(Duration::from_millis(ms)) {
            Ok(o) => {
                println!("  FAIL {what}: unexpected {o:?}");
                self.failed += 1;
            }
            Err(_) => println!("  ok   {what}: silence for {ms} ms"),
        }
    }
}

fn main() -> Result<()> {
    let engine = Engine::new(&Config::new())?;
    let wasm = std::env::args().nth(1).expect("path to plugin.wasm");
    let comp = Component::from_file(&engine, &wasm)?;

    let (tx, rx) = mpsc::channel();
    let mail = Arc::new(Mailbox {
        st: Mutex::new(MailState { inbox: VecDeque::new(), replies: HashMap::new(), closed: false, next_seq: 0 }),
        cv: Condvar::new(),
        out: tx,
    });
    let stdout = MemoryOutputPipe::new(1 << 16);
    let mut b = WasiCtx::builder();
    b.stdout(stdout.clone()).stderr(stdout.clone());
    let ctx = Ctx { wasi: b.build(), table: ResourceTable::new(), mail: mail.clone() };

    let mut linker = Linker::<Ctx>::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    molf::sdkspike::core::add_to_linker::<Ctx, HasSelf<Ctx>>(&mut linker, |c| c)?;

    let guest = std::thread::spawn(move || -> Result<()> {
        let mut store = Store::new(&engine, ctx);
        let cmd = Command::instantiate(&mut store, &comp, &linker)?;
        let _ = cmd.wasi_cli_run().call_run(&mut store)?;
        Ok(())
    });

    let mut s = Script { mail: mail.clone(), rx, failed: 0 };

    println!("new(): a timer with a unit tag");
    s.expect("timer from new", |o| matches!(o, Out::TimerAfter { ms: 100, tag } if tag == "tick"));

    println!("Started -> refresh via then");
    s.mail.post(Letter::Started);
    let seq = s.expect_run("git status", &["status", "--porcelain"]).unwrap_or(0);
    s.expect("dirty after update", |o| *o == Out::Dirty);
    s.mail.reply(seq, true, " M a.rs\n M b.rs\n");
    s.expect("dirty after then closure", |o| *o == Out::Dirty);

    println!("Opened(1): cancel a tag with an argument, refresh again");
    s.mail.post(Letter::ViewOpened(1));
    s.expect("timer cancel linger:1", |o| matches!(o, Out::TimerCancel { tag } if tag == "linger:1"));
    let seq = s.expect_run("git status again", &["status", "--porcelain"]).unwrap_or(0);
    s.expect("dirty", |o| *o == Out::Dirty);
    s.mail.reply(seq, true, " M a.rs\n M b.rs\n");
    s.expect("dirty", |o| *o == Out::Dirty);

    println!("RenderRequested(1, 1): three parts, root, commit");
    s.mail.post(Letter::RenderRequested((1, 1)));
    s.expect("begin", |o| *o == Out::Begin { view: 1, seq: 1 });
    s.expect("publish changes", |o| matches!(o, Out::Publish { part, body, .. } if part == "changes" && body == "list M a.rs=M a.rs M b.rs=M b.rs"));
    s.expect("publish commit form", |o| matches!(o, Out::Publish { part, body, .. } if part == "commit" && body == "form message"));
    s.expect("publish log with argument id", |o| matches!(o, Out::Publish { part, .. } if part == "log:git"));
    s.expect("root", |o| matches!(o, Out::SetRoot { part, .. } if part == "changes"));
    s.expect("commit", |o| *o == Out::Commit { view: 1, seq: 1 });
    s.quiet("no dirty after render", 200);

    println!("Action stage on a row: fire and forget");
    s.mail.post(Letter::Action(Action { view: 1, part: "changes".into(), id: "stage".into(), rows: vec!["a.rs".into()] }));
    let seq = s.expect_run("git add a.rs", &["add", "a.rs"]).unwrap_or(0);
    s.expect("dirty", |o| *o == Out::Dirty);
    s.mail.reply(seq, true, "");
    s.expect("dirty from the empty then", |o| *o == Out::Dirty);

    println!("Action with an argument in the id, and a part with an argument");
    s.mail.post(Letter::Action(Action { view: 1, part: "changes".into(), id: "slot:7".into(), rows: vec![] }));
    s.expect("dirty (slot stored)", |o| *o == Out::Dirty);
    s.mail.post(Letter::Action(Action { view: 1, part: "log:git".into(), id: "refresh".into(), rows: vec![] }));
    s.expect("log branch chosen by part argument", |o| matches!(o, Out::Log(m) if m == "refresh log git"));
    s.quiet("clean(): no dirty", 200);

    println!("Unknown identifiers do not reach update");
    s.mail.post(Letter::Action(Action { view: 1, part: "changes".into(), id: "bogus".into(), rows: vec![] }));
    s.expect("debug log", |o| matches!(o, Out::Log(m) if m.starts_with("debug: unknown action")));
    s.mail.post(Letter::Timer("slot:x".into()));
    s.expect("debug log", |o| matches!(o, Out::Log(m) if m.starts_with("debug: unknown timer")));
    s.quiet("no dirty", 200);

    println!("Submit empty message: reject, no dirty");
    s.mail.post(Letter::Submit(Submit { view: 1, part: "commit".into(), fields: vec![("message".into(), "".into())] }));
    s.expect("reject", |o| matches!(o, Out::Reject { view: 1, part, field, .. } if part == "commit" && field == "message"));
    s.quiet("no dirty after reject", 200);

    println!("Submit 'fix': commit, then refresh from inside the closure");
    s.mail.post(Letter::Submit(Submit { view: 1, part: "commit".into(), fields: vec![("message".into(), "fix".into())] }));
    let seq = s.expect_run("git commit -m fix", &["commit", "-m", "fix"]).unwrap_or(0);
    s.expect("dirty", |o| *o == Out::Dirty);
    s.mail.reply(seq, true, "[main abc] fix");
    s.expect("log from closure", |o| matches!(o, Out::Log(m) if m == "committed fix"));
    let seq = s.expect_run("nested refresh", &["status", "--porcelain"]).unwrap_or(0);
    s.expect("dirty", |o| *o == Out::Dirty);
    s.mail.reply(seq, true, "");

    println!("RenderRequested(1, 2): the form is gone, the SDK drops it");
    s.expect("dirty", |o| *o == Out::Dirty);
    s.mail.post(Letter::RenderRequested((1, 2)));
    s.expect("begin", |o| *o == Out::Begin { view: 1, seq: 2 });
    s.expect("publish changes (empty)", |o| matches!(o, Out::Publish { part, body, .. } if part == "changes" && body == "list"));
    s.expect("publish log", |o| matches!(o, Out::Publish { part, .. } if part == "log:git"));
    s.expect("drop-part commit", |o| *o == Out::DropPart { view: 1, part: "commit".into() });
    s.expect("root", |o| matches!(o, Out::SetRoot { .. }));
    s.expect("commit", |o| *o == Out::Commit { view: 1, seq: 2 });

    println!("Failed completion inside then: error is logged, not swallowed");
    s.mail.post(Letter::Action(Action { view: 1, part: "changes".into(), id: "refresh".into(), rows: vec![] }));
    let seq = s.expect_run("git status", &["status", "--porcelain"]).unwrap_or(0);
    s.expect("dirty", |o| *o == Out::Dirty);
    s.mail.reply(seq, false, "fatal: not a git repository");
    s.expect("error logged", |o| matches!(o, Out::Log(m) if m.starts_with("error: update failed")));
    s.expect("dirty even after Err: the banner changes the view", |o| *o == Out::Dirty);

    println!("call(200): answered in time");
    s.mail.post(Letter::Action(Action { view: 1, part: "changes".into(), id: "head".into(), rows: vec![] }));
    let seq = s.expect_run("git rev-parse HEAD", &["rev-parse", "HEAD"]).unwrap_or(0);
    s.mail.reply(seq, true, "abc123\n");
    s.expect("dirty after call", |o| *o == Out::Dirty);

    println!("call(200): no answer, TimedOut as Err from update");
    s.mail.post(Letter::Action(Action { view: 1, part: "changes".into(), id: "head".into(), rows: vec![] }));
    let t = Instant::now();
    s.expect_run("git rev-parse HEAD", &["rev-parse", "HEAD"]);
    s.expect("TimedOut logged", |o| matches!(o, Out::Log(m) if m.contains("TimedOut")));
    println!("  call returned after {:?}", t.elapsed());
    s.expect("dirty after Err", |o| *o == Out::Dirty);

    println!("Timer tick: clean(), so no dirty; Closed(1): timer with argument");
    s.mail.post(Letter::Timer("tick".into()));
    s.quiet("no dirty on tick", 200);
    s.mail.post(Letter::ViewClosed(1));
    s.expect("linger:1 armed", |o| matches!(o, Out::TimerAfter { ms: 1000, tag } if tag == "linger:1"));
    s.expect("dirty", |o| *o == Out::Dirty);
    s.mail.post(Letter::Timer("linger:1".into()));
    s.expect("linger fired with its argument", |o| matches!(o, Out::Log(m) if m == "linger for view 1 expired"));

    s.mail.post(Letter::Shutdown);
    let r = guest.join().unwrap();
    println!("guest exit: {:?}", r.is_ok());
    let log = String::from_utf8_lossy(&stdout.contents()).to_string();
    if !log.is_empty() {
        println!("guest stdout:\n{log}");
    }
    println!("\nfailed checks: {}", s.failed);
    if s.failed > 0 {
        std::process::exit(1);
    }
    Ok(())
}
