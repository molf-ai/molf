//! `showcase` — one plugin that uses the whole SDK exactly once.
//!
//! A showroom, not a tool: every archetype, every form of waiting and every
//! resource appears once, in the order the README walks them. If a line here
//! looks like a trick, that is a bug in the SDK, not a style to copy.

use molf::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

molf::messages!("i18n");

#[cfg(test)]
mod tests;

const DOCS: &str = "https://molf.example/plugins";
const RELEASE_REPO: &str = "rust-lang/rust-analyzer";
/// The document this plugin keeps in its state directory.
const RUNS: &str = "runs";

/// `plugins.showcase.*`. Defaults live in the manifest schema, not here, so a
/// human sees them before this code has ever run.
#[derive(Settings, Clone, Default, PartialEq)]
struct Cfg {
    ping_ms: u64,
    asset_url: String,
    asset_sha256: String, // a corrupted mirror becomes a failure, not a mystery
}

// -------------------------------------------------------------- identifiers

// Every identifier this plugin shares with the host is a type: action ids,
// timer tags, process tags, part ids, idempotency keys, job tags. The derive
// writes `Part::Log(id)` as `log:<id>` on the wire and reads it back, so no
// line here builds one with `format!` or takes one apart with `strip_prefix` —
// and a typo stops compiling instead of quietly matching nothing.

#[derive(Act)]
enum Act { Head, Shell, Rescan, Docs, ShowToken, Watch, CancelDownload }

#[derive(Tag)] enum Alarm { Ping, Warmup, Respawn }
#[derive(Tag)] enum Res { Echo, Asset }
#[derive(Tag)] enum Once { Seed }
#[derive(Tag)] enum Work { Release }
#[derive(Tag)] enum Part { Tree, Runs, Output, Pipeline, Latency, Setup, About, Trace, Workspace, Root }
#[derive(Tag)] enum Notice { Download, Busy, Interrupted }

// ---------------------------------------------------------------------- job

/// A job is ordinary blocking code in a second instance. It cannot see plugin
/// state, and that is the point: nothing here can stall a panel.
#[molf::job]
fn fetch_release(cx: &JobCx, repo: String) -> Result<String> {
    let token = cx.secret("showcase/token")?; // secrets travel to a job, state does not
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let res = cx.http().get(&url).bearer(&token).timeout(ms(15_000)).retry(3).send()?;
    let rel: Release = res.error_for_status()?.json()?; // blocks, and that is fine
    Ok(rel.tag_name)
}

#[derive(Deserialize)]
struct Release { tag_name: String }

/// A JSON-RPC peer in seven lines, so `content-length` has someone to talk to.
/// The host writes the header and strips it; this is the other side's copy.
const ECHO: &str = r#"
import sys
b = sys.stdin.buffer
while (line := b.readline()):
    if line.lower().startswith(b"content-length:"):
        n = int(line.split(b":")[1]); b.readline(); body = b.read(n)
        sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n%s" % (len(body), body))
        sys.stdout.buffer.flush()
"#;

const HELLO: &[u8] = br#"{"jsonrpc":"2.0","id":0,"method":"initialize"}"#;
const PING: &[u8] = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

// --------------------------------------------------------------------- model

/// A tree is two fields on a row: the host builds, collapses and virtualises
/// it. There is no tree archetype and no recursive type.
struct Node { key: String, title: String, parent: Option<String>, dir: bool }

/// One thing this plugin launched, with the verdict and the id the host gave
/// it. Numbering runs ourselves is how a counter and a restart lose a log.
#[derive(Serialize, Deserialize)]
struct Run { id: u64, what: String, outcome: Outcome, took: Span, at: Moment }

/// Label, tone and facet value declared next to each other and next to the
/// verdict they describe: deriving a label from an identifier is what makes a
/// catalogue untranslatable.
fn outcome_label(o: Outcome) -> Message {
    match o {
        Outcome::Ok => m!(o_ok),
        Outcome::Failed(_) => m!(o_failed),
        Outcome::Cancelled => m!(o_cancelled),
        Outcome::TimedOut => m!(o_timed_out),
    }
}

fn outcome_tone(o: Outcome) -> Tone {
    match o {
        Outcome::Ok => Tone::Success,
        Outcome::Failed(_) => Tone::Danger,
        Outcome::Cancelled | Outcome::TimedOut => Tone::Dim,
    }
}

/// The facet value on the wire: an identifier, never shown to anyone.
fn outcome_key(o: Outcome) -> &'static str {
    match o {
        Outcome::Ok => "ok",
        Outcome::Failed(_) => "failed",
        Outcome::Cancelled => "cancelled",
        Outcome::TimedOut => "timed-out",
    }
}

#[molf::plugin]
#[derive(Default)]
struct Showcase {
    cfg: Cfg,
    tree: Vec<Node>,
    runs: Vec<Run>,
    head: Option<String>, release: Option<String>, probe: Option<u16>,
    asset: Option<PathBuf>, has_token: bool,
    latency: Option<Series>, progress: Option<Progress>, dl: Option<DownloadId>,
    echo: Option<Proc>, pipeline: Option<Channel>, watcher: Option<WatchId>,
    watching: bool, limit: u32, pinged_at: Option<Moment>,
    dropped: u32, interrupted: u32,
}

impl Plugin for Showcase {
    fn new(cx: &mut Cx<Self>) -> Self {
        let cfg: Cfg = cx.settings();
        // `every` coalesces its ticks while we are busy — ten missed ticks are
        // one letter; `after` is a single alarm.
        cx.timer().every(ms(cfg.ping_ms), Alarm::Ping);
        cx.timer().after(ms(2_000), Alarm::Warmup);
        Self { cfg, watching: true, limit: 12, ..Default::default() }
    }

    fn update(&mut self, ev: Event, cx: &mut Cx<Self>) -> Result<()> {
        match ev {
            // ---- waking up --------------------------------------------------
            Event::Host(HostEvent::Started { cold, .. }) => self.wake(cold, cx)?,
            // ---- three ways to wait, and there are only three ---------------
            Event::Timer(Alarm::Warmup) => {
                // (1) `job`: linear blocking code elsewhere, answer via `then`.
                cx.job(fetch_release, RELEASE_REPO.to_string()).tag(Work::Release)
                    .then(|this, _cx, tag| { this.release = Some(tag?); Ok(()) });
                // (2) `then` on a host request: same shape, no second instance.
                cx.net().get(&self.cfg.asset_url).timeout(ms(10_000))
                    .then(|this, _cx, res| { this.probe = Some(res?.status()); Ok(()) });
                // (3) `call` is a window's ask, so it sits under `Event::View`
                // below, at `Act::Head`.
            }
            // ---- talking to the peer ----------------------------------------
            // Background work runs only while somebody is looking at it.
            Event::Timer(Alarm::Ping) if cx.views().any_visible() => {
                self.pinged_at = Some(cx.now());
                // The SDK writes `Content-Length`: that arithmetic is not ours to get wrong.
                if let Some(p) = &self.echo { p.write(PING)?; }
            }
            // Frames, not bytes: parser and drain are the host's, so a flooding
            // peer cannot wedge itself on a full pipe.
            Event::Proc { proc, event: ProcEvent::Frame(frame) } if proc.tag() == Some(Res::Echo) =>
                self.echoed(frame, cx),
            Event::Proc { proc, event: ProcEvent::Exited(exit) } if proc.tag() == Some(Res::Echo) => {
                self.echo = None;
                log::warn!(target: "echo", "peer gone: {}", exit.reason);
                cx.timer().after(ms(2_000), Alarm::Respawn);   // never a spin: it may be gone for good
            }
            Event::Timer(Alarm::Respawn) => self.start_echo(cx)?,
            // ---- the file system moves --------------------------------------
            // Batched and debounced at the host, `target/` and `.git/` excluded.
            Event::Watch { event: WatchEvent::Changed { changes, dropped }, .. } if self.watching => {
                log::debug!(target: "watch", "{} paths changed, {dropped} coalesced", changes.len());
                self.list_dir(None, cx);
            }
            // ---- what the supervisor tells us -------------------------------
            // The host stopped queueing input while we were frozen. Say so with a
            // number: a panel that silently ate six presses is worse.
            Event::Host(HostEvent::InputWhileBusy { dropped, .. }) => self.dropped += dropped,
            Event::Host(HostEvent::Config) => {
                self.cfg = cx.settings();
                // The same tag replaces the timer: there is no second one, and so
                // nothing to cancel first.
                cx.timer().every(ms(self.cfg.ping_ms), Alarm::Ping);
            }
            // ---- windows, and what a person does in them --------------------
            // Everything that carries a `ViewId` arrives in this one envelope,
            // and the reply that is meant for that window goes back through
            // `cx.view(view)`. The map of open views belongs to the host; this
            // plugin keeps no copy.
            Event::View { view, event } => match event {
                ViewEvent::Opened { context } | ViewEvent::Context { context } => {
                    // One watcher for the first project we are shown. The handle owns
                    // the watch: dropping it stops it, so there is no `stop` to forget.
                    if let (None, Some(root)) = (&self.watcher, context.project_root()) {
                        self.watcher = Some(cx.watch(root).include(["**/*.rs"]).debounce(ms(300)).start()?);
                    }
                    cx.view(view).commands_enabled(&[Act::Head, Act::Shell]);
                }
                // The last panel is gone: take the question we asked off the table.
                ViewEvent::Closed if cx.views().is_empty() => cx.cancel_tag(Work::Release),
                // (3) `call`: the answer inside `update`, deadline and interrupt included.
                ViewEvent::Action { id: Act::Head, .. } => self.read_head(view, cx)?,
                // A shell is a session, not a process: PTY, tab, home. `reuse` means
                // a second press lands on the first tab.
                ViewEvent::Action { id: Act::Shell, .. } => self.shell(view, cx)?,
                ViewEvent::Action { id: Act::Rescan, .. } => self.list_dir(None, cx),
                ViewEvent::Action { id: Act::CancelDownload, .. } =>
                    if let Some(d) = self.dl.take() { cx.download().cancel(d)?; },
                // `{t:?}` prints `Secret(***)`: the masking belongs to the type, not
                // to the author remembering it at every call site.
                ViewEvent::Action { id: Act::ShowToken, .. } =>
                    log::info!(target: "auth", "token in hand: {:?}", cx.secrets().get("showcase/token")?),
                ViewEvent::Action { id: Act::Watch, .. } => self.watching = !self.watching,
                // Nothing handles `Act::Docs`: the host opens a `link` and never tells us.
                // A row that declared itself `lazy` made a promise; this calls it in.
                ViewEvent::Expansion { part: Part::Tree, row, open: true } => self.list_dir(Some(&row), cx),
                // The log panel carries an input field, and what a person types there
                // comes back as its own event — never as a row of the log.
                ViewEvent::Stdin { part: Part::Output, text } => {
                    if let Some(p) = &self.echo { p.write(text.as_bytes())?; }
                }
                // A form comes back. The rejection, if any, is addressed to the
                // window that submitted: the draft it keeps is the one to mark.
                ViewEvent::Submit { part: Part::Setup, fields, .. } => self.setup(view, fields, cx)?,
                _ => {}
            },
            _ => {}
        }
        Ok(())              // an `Ok` marks the model dirty: no window is left lying
    }

    fn render(&self, view: &View, ui: &mut Ui) {
        // `parent` hangs a row, `lazy` promises children; what is open is the
        // host's business, per window. `docs` says no `at`, so it sits on the
        // panel; the two that act on a row say `ROW` out loud.
        ui.list(Part::Tree).title(m!(p_tree)).search().empty(m!(no_nodes))
            .actions([act(Act::Head, m!(a_head)).key("h").at(ROW),
                      act(Act::Shell, m!(a_shell)).key("enter").at(ROW),
                      act(Act::Rescan, m!(a_rescan)).at(EMPTY),
                      act(Act::Docs, m!(a_docs)).link(|_| DOCS.to_string())])
            .rows(self.tree.iter().map(|n| {
                let r = row(&n.key).title(d!(&n.title)).parent(n.parent.as_deref());
                if n.dir { r.lazy().icon(icon::FOLDER) } else { r.icon(icon::FILE) }   // `lazy` only where there is more
            }));

        // Columns declared once; sorting and faceting at the host; time and
        // duration travel as numbers, so "2 min ago" is said in the reader's
        // language and declined in the reader's grammar.
        ui.table(Part::Runs)
            .columns([col("what", m!(c_what)), col("outcome", m!(c_outcome)).chip(),
                      col("took", m!(c_took)).span(), col("at", m!(c_at)).moment()])
            .sort("at", Desc).search().empty(m!(no_runs))
            .facet("outcome", m!(f_outcome), outcomes())
            .rows(self.runs.iter().map(|r| row(r.id)
                .cells([text(d!(&r.what)), text(outcome_label(r.outcome)).tone(outcome_tone(r.outcome)),
                        span(r.took), moment(r.at)])
                .facet("outcome", outcome_key(r.outcome))));

        // Two channels, and not one line of either in this snapshot. The input
        // field of a log is a field, not a row: it comes back as `ViewEvent::Stdin`.
        if let Some(p) = &self.echo {
            ui.log(Part::Output).channel(p.channel()).follow().search().wrap()
                .input(field::line("send", m!(f_send)));
        }
        if let Some(ch) = self.pipeline { ui.log(Part::Pipeline).channel(ch).follow().search(); }

        // The window is declared at the series, where the points are kept; the
        // part only says how to draw them.
        ui.chart(Part::Latency).line().title(m!(p_latency))
            .series(self.latency.iter().map(Series::id));

        // Every field kind. `secret` never reaches a snapshot: we get it once.
        ui.form(Part::Setup, [
            field::line("name", m!(f_name)).required().placeholder(m!(f_name_hint)),
            field::multiline("note", m!(f_note), 4),
            field::secret("token", m!(f_token)).help(m!(f_token_help)),
            field::number("limit", m!(f_limit)).range(1.0, 64.0).step(1.0).int(),
            field::toggle("watch", m!(f_watch)).value(self.watching),
            field::select("shape", m!(f_shape), shapes()),
            field::path("root", m!(f_root)).dir(),
            field::span("every", m!(f_every)).value(ms(self.cfg.ping_ms)),
        ]).title(m!(p_setup)).submit(m!(f_save)).cancel(m!(f_cancel));

        ui.detail(Part::About).title(d!("showcase")).subtitle(m!(d_subtitle))
            .pair(m!(d_head), opt(&self.head)).copy()      // a hash exists to be copied
            .pair(m!(d_release), opt(&self.release))
            .pair(m!(d_probe), opt(&self.probe.map(|s| s.to_string())))
            .pair(m!(d_asset), opt(&text_path(self.asset.as_deref())))
            .pair(m!(d_token), if self.has_token { m!(d_yes) } else { m!(d_no) }.into())
            // The one line that differs between windows — and we never wrote
            // that map down: the context of this view comes with the view.
            .pair(m!(d_root), opt(&text_path(view.context().project_root())))
            .body(Part::Trace)
            .actions([act(Act::ShowToken, m!(a_show_token)),
                      act(Act::Watch, m!(a_watch)).on(self.watching)]);

        // The hatch: styled lines, no layout. A panel using it is marked
        // `raw text` on the plugin card, and that mark is the whole price.
        ui.text(Part::Trace).lines(self.runs.iter().rev().take(self.limit as usize).flat_map(|r|
            [line().strong(d!(&r.what)), line().indent(1).dim(outcome_label(r.outcome))]));

        ui.split(Part::Workspace, Axis::Column).parts([(Part::Tree, 0.35), (Part::About, 0.65)]);
        ui.tabs(Part::Root, [tab(Part::Workspace, m!(t_workspace)),
                             tab(Part::Runs, m!(t_runs)).count(self.runs.len() as u32),
                             tab(Part::Output, m!(t_output)), tab(Part::Pipeline, m!(t_pipeline)),
                             tab(Part::Latency, m!(t_latency)), tab(Part::Setup, m!(t_setup))]);
        ui.root(Part::Root);

        // A button of the status bar is an action record, like any other: it has
        // a label, and the label has a key in the catalogue.
        ui.status([status::item("showcase").icon(icon::BEAKER).tone(Tone::Dim)
            .text(m!(st_runs, count = self.runs.len()))
            .action(act(Act::Head, m!(a_head)))]);

        // One concept, three uses. The bar is the host's: two numbers, not pixels.
        if let Some(p) = &self.progress {
            ui.notice(Notice::Download, Tone::Info, m!(n_downloading))
                .progress(p.done, p.total)
                .action(act(Act::CancelDownload, m!(a_cancel_download)));
        }
        if self.dropped > 0 {
            ui.notice(Notice::Busy, Tone::Warning, m!(n_dropped, count = self.dropped)).dismissible();
        }
        // This one never arrived as an event: it is the `Err` a `call` gave back.
        if self.interrupted > 0 {
            ui.notice(Notice::Interrupted, Tone::Warning,
                      m!(n_interrupted, count = self.interrupted)).dismissible();
        }
    }
}

// ----------------------------------------------------------------- machinery

impl Showcase {
    /// The one place that learns what survived the last generation.
    fn wake(&mut self, cold: bool, cx: &mut Cx<Self>) -> Result<()> {
        // A document, not `std::fs::write`: a torn file is not "slightly stale
        // state", it is a history that ends in the middle of a line.
        self.runs = cx.store().get(RUNS)?;
        self.pipeline = Some(cx.journal().open("pipeline", 2_000)?);
        // The ring lives at the host: five minutes of points cost one handle.
        self.latency = Some(cx.series(m!(s_latency), Unit::Millis, mins(5), 300));
        log::info!(target: "life", "generation up, cold daemon: {cold}");
        self.start_echo(cx)?;
        self.seed(cx);
        self.list_dir(None, cx);
        self.download_asset(cx);
        Ok(())
    }

    /// A taken tag is a find, not an error: the host hands back the peer our
    /// previous generation (or a neighbouring window) left running, and says
    /// which of the two happened. A restarted peer kept its descriptor and lost
    /// its protocol state, so it is greeted again; an untouched one is not.
    fn start_echo(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        let echo = cx.process().spawn(cmd("python3").args(["-u", "-c", ECHO]))
            .stdin()                          // a pipe to stdin; framing on write is the SDK's
            .stdout(Framing::ContentLength)   // frames to us, bytes to the journal, drain at the host
            .stderr(Sink::Journal).group()    // its own group, so SIGTERM reaches the children
            .tag(Res::Echo).on_adopt(OnAdopt::Restart)
            .label("echo").start()?;
        if !echo.adopted || echo.restarted { echo.proc.write(HELLO)?; }
        self.echo = Some(echo.proc);
        Ok(())
    }

    /// Keyed by intent: after a panic mid-way the next generation reads the
    /// recorded verdict instead of doing the thing twice.
    fn seed(&mut self, cx: &mut Cx<Self>) {
        if let Some(done) = cx.process().lookup_once(Once::Seed) {
            log::info!(target: "seed", "already seeded: {:?}", done.outcome());
            return;
        }
        let (at, dir) = (cx.now(), workdir(cx));
        cx.process().run(cmd("mkdir").args(["-p", &dir]))
            .once(Once::Seed).timeout(ms(5_000)).label("seed")
            .then(move |this, cx, out| this.record("seed", at, out, cx));
    }

    /// The third form of waiting: the answer inside `update`. The deadline is an
    /// argument, never a default, and while the call runs a person reads
    /// "waiting for git rev-parse" and can press "interrupt" — which arrives
    /// here as an `Err` on this call, not as an event somebody could forget.
    fn read_head(&mut self, view: ViewId, cx: &mut Cx<Self>) -> Result<()> {
        let root = self.root_of(view, cx);       // one borrow at a time, on purpose
        let git = cmd("git").args(["rev-parse", "HEAD"]).cwd(root);
        match cx.process().run(git).label("git rev-parse").call(ms(300)) {
            Ok(out) => self.head = Some(out.check()?.stdout_text().trim().to_string()),
            Err(Error::Interrupted) => self.interrupted += 1,
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    fn shell(&mut self, view: ViewId, cx: &mut Cx<Self>) -> Result<()> {
        let root = self.root_of(view, cx);
        let s = cx.sessions().create(cmd("bash").cwd(root))
            .tag("showcase", "scratch").reuse().start()?;
        cx.sessions().send_text(s, "echo hello from showcase").submit()?;
        cx.view(view).reveal_session(s);         // in the window that asked
        Ok(())
    }

    /// A round trip: the point goes into a ring that lives at the host, so
    /// nothing in the model moved and no window needs a new snapshot.
    fn echoed(&mut self, frame: Frame, cx: &mut Cx<Self>) {
        if let (Some(sent), Some(s)) = (self.pinged_at, &self.latency) {
            s.push(cx.now(), (cx.now() - sent).as_millis() as f64);
        }
        if let Some(c) = self.pipeline {
            cx.journal().write(c, Level::Debug, &format!("echo {} bytes", frame.bytes().len()));
        }
        cx.clean();
    }

    fn setup(&mut self, view: ViewId, fields: Fields, cx: &mut Cx<Self>) -> Result<()> {
        // The host checked required, range, choice and path before this arrived;
        // what it cannot know is ours, and costs one round trip.
        if self.tree.iter().any(|n| n.title == fields.get("name")) {
            return cx.view(view).reject(Part::Setup, [("name", m!(e_name_taken))]);
        }
        // Keyboard to store: never in a snapshot, never in a log line.
        if let Some(t) = fields.opt("token") {
            cx.secrets().set("showcase/token", t)?;
            self.has_token = true;
        }
        self.watching = fields.flag("watch");
        self.limit = fields.num("limit") as u32;
        Ok(())
    }

    /// Tagged, so an update does not restart two hundred megabytes. The hash is
    /// checked as the host writes: the file is never on disk and wrong.
    fn download_asset(&mut self, cx: &mut Cx<Self>) {
        if self.asset.is_some() { return; }
        let dest = cx.paths().data.join("asset.bin");
        self.dl = Some(cx.download().url(&self.cfg.asset_url)
            .to(dest).unpack(Unpack::Gzip)
            .sha256(&self.cfg.asset_sha256).executable().tag(Res::Asset).label("demo asset")
            .on_progress(|this, _cx, p| this.progress = Some(p))
            .then(|this, _cx, done| {
                this.asset = Some(done?.path);          // the hash matched, or this is an error
                (this.progress, this.dl) = (None, None);
                Ok(())
            }));
    }

    /// Roots and children through one `run`: the panel draws while `ls` runs.
    fn list_dir(&mut self, parent: Option<&str>, cx: &mut Cx<Self>) {
        let (parent, at) = (parent.map(str::to_string), cx.now());
        let dir = match &parent { Some(p) => format!("{}/{p}", workdir(cx)), None => workdir(cx) };
        cx.process().run(cmd("ls").args(["-1", "-p", &dir])).timeout(ms(3_000)).label("ls")
            .then(move |this, cx, out| {
                let done = out?;
                if parent.is_none() { this.tree.clear(); }
                for (name, dir) in names_of(&done) {
                    let key = match &parent { Some(p) => format!("{p}/{name}"), None => name.into() };
                    this.tree.push(Node { key, title: name.into(), parent: parent.clone(), dir });
                }
                this.record("ls", at, Ok(done), cx)
            });
    }

    /// The verdict is the host's, not ours: a process killed by our own signal
    /// is `Cancelled` and never `Failed`. So is the run id — a counter of our
    /// own would start again at one after a crash and overwrite the history.
    fn record(&mut self, what: &str, at: Moment, out: Result<Completion>, cx: &mut Cx<Self>) -> Result<()> {
        let done = out?;
        self.runs.push(Run { id: done.id, what: what.into(), outcome: done.outcome(),
                             took: cx.now() - at, at });
        cx.store().set(RUNS, &self.runs)?;
        if let Some(ch) = self.pipeline { cx.journal().write(ch, Level::Info, &format!("{what} finished")); }
        Ok(())
    }

    fn root_of(&self, view: ViewId, cx: &Cx<Self>) -> PathBuf {
        cx.views().get(view).and_then(|c| c.project_root()).map(Path::to_path_buf).unwrap_or_default()
    }
}

// ------------------------------------------------------------------- pieces

fn workdir(cx: &Cx<Showcase>) -> String { cx.paths().data.join("work").to_string_lossy().into_owned() }

/// `ls -p` marks directories with a slash: the cheapest source of `lazy`.
fn names_of(out: &Completion) -> impl Iterator<Item = (&str, bool)> {
    out.stdout_text().lines().filter(|l| !l.is_empty())
        .map(|l| match l.strip_suffix('/') { Some(n) => (n, true), None => (l, false) })
}

fn text_path(p: Option<&Path>) -> Option<String> { p.map(|p| p.display().to_string()) }
fn opt(v: &Option<String>) -> Label { match v { Some(s) => d!(s), None => m!(d_none).into() } }

fn outcomes() -> [(&'static str, Message); 4] {
    [("ok", m!(o_ok)), ("failed", m!(o_failed)),
     ("cancelled", m!(o_cancelled)), ("timed-out", m!(o_timed_out))]
}

fn shapes() -> [(&'static str, Message); 3] {
    [("line", m!(sh_line)), ("area", m!(sh_area)), ("bars", m!(sh_bars))]
}
