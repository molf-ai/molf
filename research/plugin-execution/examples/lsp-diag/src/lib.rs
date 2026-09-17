//! rust-analyzer diagnostics for the worktree behind each view.
//!
//! Reads top to bottom: identifiers, settings, state, the loop, the panel, then
//! installing and running the server. Nothing here waits — every slow thing is a
//! `job`, a `then` or a timer, so `update` returns inside the host's 300 ms.

use molf::jsonrpc::{self as rpc, Message};
use molf::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

molf::messages!("i18n");

const LATEST: &str = "https://api.github.com/repos/rust-lang/rust-analyzer/releases/latest";
/// The retry policy and the sentence in the banner read the same number, so the
/// two can never disagree about how many restarts «keeps stopping» means.
const MAX_TRIES: u32 = 5;
/// The one request whose reply the handshake waits for.
const INIT: u64 = 1;

/// Resource tags. A tag outlives the generation, so it is the identity of the
/// server, of the release lookup and of the 180 MB download — and a typed one
/// arrives back as `Res::Lsp(worktree)` instead of a byte slice of a string.
#[derive(Tag)]
enum Res { Lsp(String), Resolve, Download }

/// Timer tags. `Linger` is the minute a worktree keeps its server after the last
/// panel leaves; `Redial` is the backoff after a crash.
#[derive(Tag)]
enum Alarm { Linger(String), Redial(String) }

/// Part ids. One panel, one variant — but a type, so the id in the manifest
/// (`panel.id = "diags"`, which is how the derive spells `Part::Diags`) and the
/// id in `render` cannot drift apart from a typo.
#[derive(Tag)]
enum Part { Diags }

/// Action ids. The panel declares `Open` on its rows; the three banners declare
/// the rest, each beside the label it shows.
#[derive(Act)]
enum Act { Open, Restart, Update, Cancel }

/// `plugins.lsp-diag.*`. A hand-written `server_path` switches the installer off
/// entirely: someone who builds rust-analyzer from source must never discover
/// that we downloaded 180 MB over their build.
#[derive(Settings, PartialEq)]
struct Cfg {
    server_path: Option<String>,
    min_severity: Severity,
    exclude: Vec<String>,
    /// A template, not a program name: `vim +12 a.rs` and `code -g a.rs:12`
    /// cannot be derived from one another, so the person writes the whole line.
    editor: String,
}

#[molf::plugin]
struct LspDiag {
    cfg: Cfg,
    binary: Option<PathBuf>,
    install: Install,
    /// By worktree: three windows on two worktrees are two servers (req. 7).
    /// Which window looks at which worktree is the host's map, not a copy here.
    servers: Vec<Server>,
}

enum Install { Idle, Downloading { done: u64, total: Option<u64> }, Failed(String) }

struct Server {
    wt: String,
    /// `None` once the process died — the entry stays, because its diagnostics
    /// and its error text are what the panel shows while the server is down.
    proc: Option<Proc>,
    /// Held, not merely started: the handle owns the watcher, so dropping this
    /// row stops it. That is the whole reason a settings change no longer
    /// leaves one watcher per worktree behind.
    watch: WatchId,
    diags: BTreeMap<String, Vec<Diag>>,
    backoff: Backoff,
    error: Option<String>,
}

struct Diag { key: String, file: String, line: u32, message: String, severity: Severity }

impl Plugin for LspDiag {
    fn new(cx: &mut Cx<Self>) -> Self {
        let cfg: Cfg = cx.settings();
        // The binary lives in the data dir, which outlives a new build of this
        // plugin and a daemon restart alike (req. 6): a new generation only has
        // to notice that the file is already there.
        let binary = cfg.server_path.clone().map(PathBuf::from).or_else(|| installed(cx));
        Self { cfg, binary, install: Install::Idle, servers: vec![] }
    }

    fn update(&mut self, ev: Event, cx: &mut Cx<Self>) -> Result<()> {
        match ev {
            // Views are replayed after a restart, but nothing promises they still
            // point at the same worktrees: give every survivor the same 60 s
            // grace a closed panel gets and let `ensure` cancel it.
            Event::Host(HostEvent::Started { resources, .. }) => {
                for r in resources.iter() {
                    if let Some(Res::Lsp(wt)) = r.tag() { cx.timer().after(ms(60_000), Alarm::Linger(wt)); }
                }
            }
            Event::Host(HostEvent::Config) => self.reconfigure(cx)?,
            Event::View { view, event } => match event {
                ViewEvent::Opened { context } | ViewEvent::Context { context } => {
                    let Some(wt) = context.worktree().map(str::to_owned) else { return Ok(()) };
                    self.ensure(&wt, cx)?;
                }
                // Not at once: dragging the panel into the other window must not
                // cost a `cargo metadata` and an index warm-up.
                ViewEvent::Closed => self.linger_idle(cx),
                ViewEvent::Action { id: Act::Open, rows, .. } => self.open_in_editor(view, &rows, cx)?,
                ViewEvent::Action { id: Act::Restart, .. } => self.restart(view, cx)?,
                // Requirement 1's update button: asking GitHub again is the whole
                // check, because a release we already hold hashes to the same
                // sha256 and the download step is where that gets decided.
                ViewEvent::Action { id: Act::Update, .. } => { self.install = Install::Idle; self.resolve(cx)?; }
                // A cancelled handle never calls `then`, so «idle again» is said
                // here and not in a branch that will never run.
                ViewEvent::Action { id: Act::Cancel, .. } => {
                    cx.cancel_tag(Res::Resolve);
                    cx.cancel_tag(Res::Download);
                    self.install = Install::Idle;
                }
                _ => {}
            },
            Event::Timer(Alarm::Redial(wt)) => self.ensure(&wt, cx)?,
            // By tag, not by handle: a server adopted from the previous
            // generation that no window ever claimed has no handle here.
            Event::Timer(Alarm::Linger(wt)) if !cx.views().any_on(&wt) => self.stop(&wt, cx)?,
            Event::Proc { proc, event: ProcEvent::Frame(frame) } => self.frame_arrived(&proc, frame)?,
            Event::Proc { proc, event: ProcEvent::Exited(exit) } => self.server_exited(&proc, exit, cx)?,
            Event::Watch { watch, event: WatchEvent::Changed { changes, dropped } } =>
                self.files_changed(watch, &changes, dropped)?,
            _ => {}
        }
        Ok(())
    }

    fn render(&self, view: &View, ui: &mut Ui) {
        let wt = view.context().worktree().unwrap_or_default();
        let srv = self.servers.iter().find(|s| s.wt == wt);
        // A banner button is a record, not an id: it carries its own label, and
        // it is declared here, where the banner is — not borrowed from the list
        // below, where it would grow a button on every diagnostic.
        match &self.install {
            Install::Downloading { done, total } => {
                ui.notice("dl", Tone::Info, m!(downloading_server))
                    .progress(*done, *total)
                    .action(act(Act::Cancel, m!(cancel)));
            }
            Install::Failed(e) => {
                ui.notice("dl", Tone::Error, m!(download_failed))
                    .body(d!(e))
                    .action(act(Act::Update, m!(update_server)));
            }
            Install::Idle => {}
        }
        if let Some(e) = srv.and_then(|s| s.error.as_deref()) {
            ui.notice("srv", Tone::Error, m!(server_failed, tries = MAX_TRIES as i64))
                .body(d!(e))
                .action(act(Act::Restart, m!(restart)));
        }
        // The tree is `parent`, the level switches are a facet, the text box is
        // `search`: collapsing, typing and filtering happen in the host, and none
        // of them costs a trip into the plugin (req. 4).
        ui.list(Part::Diags)
            .search()
            .facet("severity", m!(f_severity), severities())
            .actions([act(Act::Open, m!(open_in_editor)).key("enter").at(ROW)])
            .empty(m!(no_diagnostics))
            .rows(srv.into_iter().flat_map(|s| s.diags.iter()).flat_map(|(file, ds)| {
                std::iter::once(row(file).title(d!(file)).chips([m!(d_count, count = ds.len() as i64)]))
                    .chain(ds.iter().map(move |d| row(&d.key)
                        .parent(file)
                        .title(d!(&d.message))
                        .subtitle(m!(at_line, line = d.line as i64))
                        .facet("severity", d.severity.as_str())
                        .tone(d.severity.tone())))
            }));
        ui.status([status::item("errors").icon(icon::ERROR)
            .text(m!(error_count, count = srv.map_or(0, Server::errors)))]);
        ui.root(Part::Diags);
    }
}

/// Two small requests that only make sense one after the other. As a `job` they
/// are two lines; in `update` they would be a two-step state machine whose only
/// reason to exist is not blocking the panel.
#[molf::job]
fn resolve_release(cx: &JobCx, want: Platform) -> Result<Asset> {
    let rel: Release = cx.http().get(LATEST).retry(3).send()?.error_for_status()?.json()?;
    let a = rel.assets.iter()
        .find(|a| a.name.contains(&want.triple()) && !a.name.ends_with(".sha256"))
        .ok_or_else(|| Error::invalid("no release asset for this platform"))?;
    let sums = cx.http().get(format!("{}.sha256", a.url)).retry(3).send()?.error_for_status()?.text()?;
    Ok(Asset { url: a.url.clone(),
               sha256: sums.split_whitespace().next().unwrap_or_default().into(),
               unpack: if a.name.ends_with(".zip") { Unpack::Zip } else { Unpack::Gzip } })
}

impl LspDiag {
    fn resolve(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        if !matches!(self.install, Install::Idle | Install::Failed(_)) { return Ok(()) }
        self.install = Install::Downloading { done: 0, total: None };
        // Read out of `cx` first: a builder that takes `cx` and an argument that
        // also takes `cx` borrows it twice in one expression.
        let want = cx.platform();
        cx.job(resolve_release, want).tag(Res::Resolve).then(|this, cx, asset| {
            let asset = match asset { Ok(a) => a, Err(e) => return this.failed(e) };
            let dest = cx.paths().data.join("rust-analyzer");
            // Tagged, so 180 MB do not start over because the author shipped a new
            // build of this plugin. Unpack, checksum and chmod are one atomic
            // step, so "downloaded but not executable" is not a state that exists.
            cx.download()
                .url(&asset.url)
                .to(dest)
                .unpack(asset.unpack).sha256(&asset.sha256).executable()
                .tag(Res::Download).label("rust-analyzer")
                .on_progress(|this, _cx, p| {
                    this.install = Install::Downloading { done: p.done, total: p.total };
                })
                .then(|this, cx, done| {
                    // No «cancelled» case: cancelling by tag means this closure is
                    // never called, and the button that cancels says so itself.
                    let done = match done { Ok(d) => d, Err(e) => return this.failed(e) };
                    this.install = Install::Idle;
                    this.binary = Some(done.path);
                    for wt in viewed(cx) { this.ensure(&wt, cx)?; }
                    Ok(())
                });
            Ok(())
        });
        Ok(())
    }

    /// One server per worktree, and the host enforces it rather than a refcount
    /// here: the tag is the identity, so the third window on the same worktree is
    /// handed the same process instead of a second rust-analyzer.
    fn ensure(&mut self, wt: &str, cx: &mut Cx<Self>) -> Result<()> {
        cx.timer().cancel(Alarm::Linger(wt.to_owned()));
        if self.servers.iter().any(|s| s.wt == wt && s.proc.is_some()) { return Ok(()) }
        let Some(bin) = self.binary.clone() else { return self.resolve(cx) };
        let ra = cx.process()
            .spawn(cmd(&bin).args(["--stdio"]).cwd(wt).env("RA_LOG", "error"))
            .stdin()
            .stdout(Framing::ContentLength) // frames, not bytes: no parser lives here
            .stderr(Sink::Journal)          // the host drains it: a full pipe never wedges the server
            .group()                        // SIGTERM must reach `cargo check`, not only the server
            .tag(Res::Lsp(wt.to_owned()))
            .on_adopt(OnAdopt::Restart)     // stateful: a live handle over a dead handshake is a lie
            .label("rust-analyzer")
            .start()?;
        // A held tag is a find, not an error: the server outlived our generation,
        // or the window next door already has it. Only a fresh or restarted
        // process still owes us a handshake — and `initialized` is not sent here,
        // it waits for the reply to this request in `frame_arrived`.
        if !ra.adopted || ra.restarted {
            ra.write(&rpc::request(INIT, "initialize", init_params(wt)))?;
        }
        if let Some(s) = self.server_mut(wt) {
            // The watcher belongs to the worktree, not to the process: a server
            // that died and came back keeps the one it had, and a second one is
            // never started for the same tree.
            s.proc = Some(ra.proc);
            s.error = None;
            s.backoff.reset();
            return Ok(());
        }
        // The host watcher, not polling from the guest: polling means waking the
        // guest forever and walking the tree every tick, while the watcher is one
        // subscription per worktree, debounced and de-duplicated outside, and it
        // says `degraded` out loud past 20 000 directories instead of going quiet.
        // The price: the batching policy is the host's, not ours.
        let watch = cx.watch(wt)
            .include(["**/*.rs", "**/Cargo.toml"])
            .exclude(self.cfg.exclude.iter())
            .debounce(ms(300))
            .start()?;
        self.servers.push(Server {
            wt: wt.into(), proc: Some(ra.proc), watch, diags: BTreeMap::new(),
            backoff: Backoff::exponential(ms(1_000), ms(60_000)).max_tries(MAX_TRIES),
            error: None,
        });
        Ok(())
    }

    /// Diagnostics arrive whenever the server feels like it — that is the normal
    /// mode of LSP, not a reply. The snapshot goes stale on its own, so a
    /// thousand frames are still one repaint: no coalescing counter here.
    fn frame_arrived(&mut self, proc: &Proc, frame: Frame) -> Result<()> {
        let Some(Res::Lsp(wt)) = proc.tag() else { return Ok(()) };
        match rpc::parse(frame.bytes())? {
            // LSP says `initialized` follows the *reply* to `initialize`, and a
            // server is free to answer nothing until it has. Sending both back to
            // back is the mistake this example exists to not make.
            Message::Response { id: INIT, .. } => {
                proc.write(&rpc::notify("initialized", json!({})))?;
            }
            Message::Notification { method, params } if method == "textDocument/publishDiagnostics" => {
                let min = self.cfg.min_severity;
                if let Some(s) = self.server_mut(&wt) { s.apply(serde_json::from_value(params)?, min) }
            }
            _ => {}
        }
        Ok(())
    }

    fn server_exited(&mut self, proc: &Proc, exit: Exit, cx: &mut Cx<Self>) -> Result<()> {
        let Some(Res::Lsp(wt)) = proc.tag() else { return Ok(()) };
        // The host counts our own SIGTERM as cancelled, so a linger or a settings
        // restart never masquerades as a crash.
        if let Outcome::Cancelled = exit.outcome() {
            self.servers.retain(|s| s.wt != wt);
            return Ok(());
        }
        let Some(s) = self.server_mut(&wt) else { return Ok(()) };
        s.proc = None;
        match s.backoff.next() {
            Some(wait) => cx.timer().after(wait, Alarm::Redial(wt)),
            // The policy ran out of tries on its own: no counter beside it.
            None => s.error = Some(exit.reason),
        }
        Ok(())
    }

    /// `workspace/didChangeWatchedFiles`, not `textDocument/didChange`: this
    /// plugin is not an editor and never opened a document, so the only way to
    /// send didChange would be to pull every touched file into guest memory and
    /// pretend otherwise. Deliberate departure from the letter of requirement 3.
    fn files_changed(&self, watch: WatchId, changes: &[(PathBuf, Change)], dropped: u32) -> Result<()> {
        let Some(p) = self.servers.iter().find(|s| s.watch == watch).and_then(|s| s.proc.as_ref())
        else { return Ok(()) };
        // Coalescing is the host's policy, and `dropped` is the whole of what we
        // learn about it: those paths are gone, so say it out loud rather than
        // let the server believe it saw everything.
        if dropped > 0 {
            log::warn!(target: "watch", "host coalesced {dropped} file changes");
        }
        let ch: Vec<_> = changes.iter().map(|(f, c)| json!({"uri": uri(f), "type": kind(*c)})).collect();
        p.write(&rpc::notify("workspace/didChangeWatchedFiles", json!({ "changes": ch })))?;
        Ok(())
    }

    fn open_in_editor(&self, view: ViewId, rows: &[String], cx: &mut Cx<Self>) -> Result<()> {
        // `rows` carries the row under the cursor when nothing is selected, so
        // «the row I clicked» needs no second field.
        let Some(key) = rows.first() else { return Ok(()) };
        let Some((wt, sid)) = cx.views().get(view)
            .and_then(|c| Some((c.worktree()?.to_owned(), c.session()?))) else { return Ok(()) };
        let Some(d) = self.diag(&wt, key) else { return Ok(()) };
        let line = self.cfg.editor.replace("{file}", &d.file).replace("{line}", &d.line.to_string());
        cx.sessions().send_text(sid, &line).submit()?;
        Ok(())
    }

    /// Restarting means the process, not our row: the tag is the identity, so
    /// dropping the row alone would get the same live server handed back.
    fn restart(&mut self, view: ViewId, cx: &mut Cx<Self>) -> Result<()> {
        let Some(wt) = cx.views().get(view).and_then(|c| c.worktree()).map(str::to_owned)
        else { return Ok(()) };
        self.stop(&wt, cx)?;
        self.ensure(&wt, cx)
    }

    /// cwd, env and excludes are baked in at spawn, so the honest answer to
    /// changed settings is a restart, not a patch (req. 5).
    fn reconfigure(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        self.cfg = cx.settings();
        self.binary = self.cfg.server_path.clone().map(PathBuf::from).or_else(|| installed(cx));
        for wt in self.watched() { self.stop(&wt, cx)?; }
        for wt in viewed(cx) { self.ensure(&wt, cx)?; }
        Ok(())
    }

    /// Stops the server and forgets the row; the watcher stops with the row,
    /// because the handle lives in it. Re-spawning right after is safe on
    /// purpose: `on_adopt(Restart)` means a tag its dying holder still owns is
    /// restarted rather than handed back half-dead.
    fn stop(&mut self, wt: &str, cx: &mut Cx<Self>) -> Result<()> {
        self.servers.retain(|s| s.wt != wt);
        cx.process().signal_by_tag(Res::Lsp(wt.to_owned()), Signal::Term)?;
        Ok(())
    }

    /// Every worktree nobody looks at any more gets the grace period, not the axe.
    fn linger_idle(&self, cx: &mut Cx<Self>) {
        let idle: Vec<String> = self.watched().into_iter()
            .filter(|wt| !cx.views().any_on(wt)).collect();
        for wt in idle { cx.timer().after(ms(60_000), Alarm::Linger(wt)); }
    }

    fn failed(&mut self, e: Error) -> Result<()> {
        self.install = Install::Failed(e.to_string());
        Ok(())
    }
    fn server_mut(&mut self, wt: &str) -> Option<&mut Server> {
        self.servers.iter_mut().find(|s| s.wt == wt)
    }
    fn watched(&self) -> Vec<String> { self.servers.iter().map(|s| s.wt.clone()).collect() }
    fn diag(&self, wt: &str, key: &str) -> Option<&Diag> {
        self.servers.iter().find(|s| s.wt == wt)?.diags.values().flatten().find(|d| d.key == key)
    }
}

/// The worktrees somebody is actually looking at. The map is the host's; this is
/// a question asked of it, not a copy kept in step by hand.
fn viewed(cx: &Cx<LspDiag>) -> BTreeSet<String> {
    cx.views().filter_map(|(_, c)| c.worktree().map(str::to_owned)).collect()
}

impl Server {
    fn errors(&self) -> i64 {
        self.diags.values().flatten().filter(|d| d.severity == Severity::Error).count() as i64
    }
    /// A whole file is republished at a time, so the file is the unit of
    /// replacement: no merging, no stale rows, no bookkeeping of keys.
    fn apply(&mut self, pd: Published, min: Severity) {
        let file = pd.uri.trim_start_matches("file://").to_string();
        let ds: Vec<_> = pd.diagnostics.into_iter()
            .map(|w| Diag { key: format!("{file}:{}:{}", w.range.start.line, w.range.start.character),
                            file: file.clone(), line: w.range.start.line + 1,
                            message: w.message, severity: Severity::from_lsp(w.severity.unwrap_or(2)) })
            .filter(|d| d.severity <= min)
            .collect();
        if ds.is_empty() { self.diags.remove(&file); } else { self.diags.insert(file, ds); }
    }
}

#[derive(Settings, Clone, Copy, PartialEq, PartialOrd)]
#[settings(rename_all = "lowercase")]
enum Severity { Error, Warning, Info, Hint }

impl Severity {
    fn from_lsp(n: u8) -> Self { [Self::Error, Self::Warning, Self::Info, Self::Hint][n.clamp(1, 4) as usize - 1] }
    fn as_str(self) -> &'static str { ["error", "warning", "info", "hint"][self as usize] }
    fn tone(self) -> Tone { [Tone::Danger, Tone::Warning, Tone::Normal, Tone::Dim][self as usize] }
}

/// Facet labels are declared whole, beside the code that uses them: a label is
/// never derived from the identifier it sits next to.
fn severities() -> [(&'static str, Message); 4] {
    [("error", m!(sev_error)), ("warning", m!(sev_warning)),
     ("info", m!(sev_info)), ("hint", m!(sev_hint))]
}

fn installed(cx: &Cx<LspDiag>) -> Option<PathBuf> {
    let p = cx.paths().data.join("rust-analyzer");
    p.exists().then_some(p)
}
fn uri(p: &Path) -> String { format!("file://{}", p.display()) }
fn kind(c: Change) -> u8 { match c { Change::Created => 1, Change::Modified => 2, Change::Removed => 3 } }
fn init_params(wt: &str) -> serde_json::Value {
    json!({ "processId": null, "rootUri": format!("file://{wt}"),
            "capabilities": { "workspace": { "didChangeWatchedFiles": { "dynamicRegistration": false } } } })
}

#[derive(Deserialize)] struct Release { assets: Vec<ReleaseAsset> }
#[derive(Deserialize)] struct ReleaseAsset { name: String, #[serde(rename = "browser_download_url")] url: String }
#[derive(Serialize, Deserialize)] struct Asset { url: String, sha256: String, unpack: Unpack }
#[derive(Deserialize)] struct Published { uri: String, diagnostics: Vec<Wire> }
#[derive(Deserialize)] struct Wire { range: WireRange, message: String, severity: Option<u8> }
#[derive(Deserialize)] struct WireRange { start: WirePos }
#[derive(Deserialize)] struct WirePos { line: u32, character: u32 }
