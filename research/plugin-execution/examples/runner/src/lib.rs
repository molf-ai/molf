//! runner — finds the commands of a project and runs them: a tree of recipes,
//! live output, a dependency graph, watch mode and history. The
//! requirement-to-code map is in README.md.

use molf::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

molf::messages!("i18n");

const RING: u32 = 2000;      // 4.2/4.6: lines the live tab keeps, and lines read back from a saved log
const KEEP: usize = 100;     // 4.6: runs remembered by history
const FAV_SLOTS: usize = 9;  // 4.1: slots declared in the manifest
const HISTORY: &str = "history";

#[derive(Settings)] struct Cfg { shell: String, env: BTreeMap<String, String>, watch: BTreeMap<String, Vec<String>>, log_mb: u64 }

/// Action identifiers are a type. `Slot` is the manifest command behind
/// `alt-1`…`alt-9`; it arrives in the same branch shape as a panel button,
/// because a hot key is not a reason for a second branch.
#[derive(Act)] enum Act { Run, Terminal, Fav, Watch, Retry, Cancel, CancelAll, Slot(u8) }

/// Timers: the hard half of a cancel, addressed by the run it escalates.
#[derive(Tag)] enum Alarm { Kill(ProcId) }

/// Part identifiers. The live log of a run carries the run inside it, so an
/// action arriving from any window names the run without a string to parse.
#[derive(Tag)] enum Part { Root, Recipes, Plan, History, Saved, Run(ProcId) }

/// A recipe: what runs it and what it waits for. `group` is where it was found
/// and is also the parent of its row in the tree (4.1).
#[derive(Clone, Serialize, Deserialize)] struct Recipe { id: String, name: String, group: String, line: String, deps: Vec<String>, doc: Option<String> }

/// A live run. Not one line of output lives here and none ever can (4.7).
struct Run { recipe: String, proc: Proc, started: Moment, live: PathBuf }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Status { Queued, Running, Ok, Failed, Cancelled, Skipped }

impl Status {
    /// Label and tone are declared next to the status: deriving a label from
    /// the name of the variant is forbidden (L4.2).
    fn face(self) -> (Message, Tone) {
        match self {
            Status::Queued => (m!(st_queued), Tone::Dim),
            Status::Running => (m!(st_running), Tone::Accent),
            Status::Ok => (m!(st_ok), Tone::Success),
            Status::Failed => (m!(st_failed), Tone::Danger),
            Status::Cancelled => (m!(st_cancelled), Tone::Dim),
            Status::Skipped => (m!(st_skipped), Tone::Warning),
        }
    }
}

/// One line of history. The run is named by the host, and the log it left is
/// named here rather than computed again: a file the entry cannot point at is
/// a saved run nobody can open.
#[derive(Clone, Serialize, Deserialize)]
struct Entry { run: ProcId, name: String, started: Moment, took: Span, status: Status,
               code: Option<i32>, log: PathBuf }

/// A wave of the graph: what was ordered, what passed, what fell over, what was
/// never reached. The topology is recomputed on every completion — that is
/// cheaper than repairing a live sorted list after a failure (4.3).
#[derive(Default)] struct Plan { want: HashSet<String>, done: HashSet<String>,
                                 failed: HashSet<String>, skipped: HashSet<String> }

#[molf::plugin]
#[derive(Default)]
struct Runner {
    root: PathBuf,
    logs: PathBuf,
    recipes: Vec<Recipe>,
    dotenv: Vec<(String, String)>,
    running: HashMap<ProcId, Run>,
    plan: Plan,
    /// Recipes whose files changed while they were running. They are started
    /// again as soon as the run they would have interrupted is over (4.5).
    again: HashSet<String>,
    fav: Vec<String>,
    history: Vec<Entry>,
    /// One watcher for the plugin; it holds the recipe switched on last. The
    /// handle is the watcher: dropping it stops the watch.
    watch: Option<(WatchId, String)>,
    cfg: Cfg,
}

impl Plugin for Runner {
    fn new(cx: &mut Cx<Self>) -> Self {
        Self { logs: cx.paths().cache.join("logs"), cfg: cx.settings(), ..Default::default() }
    }

    fn update(&mut self, ev: Event, cx: &mut Cx<Self>) -> Result<()> {
        match ev {
            // History outlives both a plugin crash and a daemon restart: it is
            // on disk. A live run takes no tag on purpose — a process no
            // generation is watching is of use to nobody, and its outcome is
            // already written down.
            Event::Host(HostEvent::Started { .. }) => self.history = cx.store().get(HISTORY)?,
            Event::Host(HostEvent::Config) => { self.cfg = cx.settings(); self.scan(cx); }
            Event::Watch { event: WatchEvent::Changed { .. }, .. } => self.changed(cx)?,

            // Everything that names a window comes in one envelope, so `view`
            // is bound once for every branch that needs it.
            Event::View { view, event } => match event {
                ViewEvent::Opened { context } => self.open(view, &context, cx)?,
                // The panel was dragged into a window with another project: the
                // tree of the old one must not stay on screen.
                ViewEvent::Context { context } => self.open(view, &context, cx)?,
                // The last panel is gone — watch goes with it (4.5). What is
                // running is left alone: a run belongs to the plugin, not a window.
                ViewEvent::Closed => if cx.views().is_empty() { self.set_watch(None, cx)?; },

                ViewEvent::Action { id: Act::Run, rows, .. } => self.start(&rows, cx)?,
                ViewEvent::Action { id: Act::Terminal, rows, .. } =>
                    if let Some(r) = picked(&rows) { self.terminal(r, view, cx)? },
                ViewEvent::Action { id: Act::Fav, rows, .. } =>
                    if let Some(r) = picked(&rows) { self.favourite(r, cx)? },
                ViewEvent::Action { id: Act::Watch, rows, .. } =>
                    self.set_watch(picked(&rows).map(str::to_string), cx)?,
                ViewEvent::Action { id: Act::Retry, .. } => self.retry(cx)?,
                // Cancelling from any window: a run is addressed by its part, not
                // by what happens to be selected in the window that asked (4.7).
                ViewEvent::Action { id: Act::Cancel, part: Part::Run(r), .. } => self.cancel(r, cx)?,
                ViewEvent::Action { id: Act::CancelAll, .. } => for r in self.run_ids() { self.cancel(r, cx)?; },
                ViewEvent::Action { id: Act::Slot(n), .. } => self.slot(n, cx)?,
                // An interactive script waiting for "y": the input field lives in
                // the log part itself (4.4).
                ViewEvent::Stdin { part: Part::Run(r), text } => self.stdin(r, &text)?,
                _ => {}
            },
            Event::Proc { proc, event: ProcEvent::Exited(exit) } => self.exited(proc, exit, cx)?,
            // Politeness went unheard, so hard it is. The output is read to the
            // end by the host, and the status is set by the host too.
            Event::Timer(Alarm::Kill(r)) =>
                if let Some(run) = self.running.get(&r) { run.proc.signal(Signal::Kill)?; },
            _ => {}
        }
        Ok(())
    }

    fn render(&self, view: &View, ui: &mut Ui) {
        ui.list(Part::Recipes)
            .search().select(Select::Single)
            .actions([act(Act::Run, m!(run)).key("enter").at(ROW),
                      act(Act::Terminal, m!(run_in_terminal)).key("t").at(ROW),
                      act(Act::Fav, m!(favourite)).key("f").at(ROW),
                      act(Act::Watch, m!(watch)).on(self.watch.is_some()).key("w").at(ROW),
                      act(Act::Retry, m!(retry_failed))])
            .empty(m!(no_recipes))
            .rows(self.groups().into_iter().map(|g| row(&g).title(d!(&g)).tone(Tone::Dim))
                .chain(self.recipes.iter().map(|r| row(&r.id).parent(&r.group)
                    .title(d!(&r.name))
                    .subtitle(r.doc.as_deref().map(d!))
                    .chips(r.deps.iter().map(|d| d!(short(d))))
                    .icon(if self.fav.contains(&r.id) { icon::STAR } else { icon::PLAY }))));

        for (id, run) in &self.running {
            // 4.2: the ring, the follow, the pause, the filter and the SGR
            // colouring are the host's. An SGR parser of our own is knowingly
            // not written: output does not enter the plugin at all, so there is
            // nothing here to colour and no reason to.
            ui.log(Part::Run(*id)).channel(run.proc.channel()).follow().search().input("stdin")
                .actions([act(Act::Cancel, m!(cancel)).confirm(m!(cancel_q))]);
        }

        // 4.3: the graph is a tree of "who waits for whom" rather than a
        // diagram: the vocabulary has no diagram node and will not grow one
        // (decision-ui §2.3), and a tree of rows gives the same knowledge plus
        // the keyboard of a list for free.
        ui.list(Part::Plan).empty(m!(plan_empty)).rows(self.recipes.iter()
            .filter(|r| self.plan.knows(&r.id))
            .map(|r| { let (msg, tone) = self.plan.status(&r.id, &self.running).face();
                       row(&r.id).parent(r.deps.first()).title(d!(&r.name)).subtitle(msg).tone(tone) }));

        // Saved output is published for the selected row only: a hundred parts
        // for a hundred entries is a hundred files open at the host for
        // nothing (4.6). The selection belongs to the host, and reading it here
        // needs no subscription: `notify` wakes `update`, and nothing outside
        // `render` depends on what is picked.
        let saved = view.selection(Part::History).first().and_then(|k| self.entry(k));
        ui.table(Part::History)
            .columns([col("name", m!(c_name)), col("started", m!(c_started)).moment(),
                      col("took", m!(c_took)).span(), col("status", m!(c_status)).chip()])
            .sort("started", Desc).search().select(Select::Single)
            .empty(m!(no_history))
            .rows(self.history.iter().map(|h| { let (msg, tone) = h.status.face();
                row(h.run)
                    .cells([text(d!(&h.name)), moment(h.started), span(h.took), text(msg).tone(tone)])
                    // Only the selected row points at the log: a reference to a
                    // part this snapshot does not publish is a `render` error.
                    .detail(saved.filter(|s| s.run == h.run).map(|_| Part::Saved)) }));
        if let Some(h) = saved { ui.log(Part::Saved).from_file(&h.log).tail(RING).search(); }

        ui.tabs(Part::Root, [tab(Part::Recipes, m!(t_recipes)), tab(Part::Plan, m!(t_plan)),
                             tab(Part::History, m!(t_history))].into_iter()
            .chain(self.running.iter().map(|(id, r)| tab(Part::Run(*id), d!(short(&r.recipe))).closable())));
        ui.root(Part::Root);
    }
}

impl Runner {
    /// A view was opened, or the one it sits in changed project. Both answers
    /// are the same: publish the slots for that view, and switch the tree if
    /// the project underneath is a different one.
    fn open(&mut self, view: ViewId, ctx: &Context, cx: &mut Cx<Self>) -> Result<()> {
        // Slots with no recipe behind them are dimmed by the palette with a
        // reason — instead of dynamic command registration, which does not
        // exist (decision-ui §3.5).
        cx.view(view).commands_enabled(&self.slots());
        let Some(root) = ctx.project_root() else { return Ok(()) };
        if root == self.root { return Ok(()) }
        self.set_watch(None, cx)?;      // the watcher was aimed at the old project
        self.root = root.to_path_buf();
        self.fav = cx.store().get(&fav_key(&self.root))?;   // favourites belong to the project
        self.scan(cx);
        Ok(())
    }

    /// Discovery blocks all the way through: it runs `just`, reads three files
    /// and `.env`. That is precisely the case the second instance exists for
    /// (4.1).
    fn scan(&mut self, cx: &mut Cx<Self>) {
        cx.job(discover, self.root.clone()).then(|this, cx, found| {
            let found = found?;
            (this.recipes, this.dotenv) = (found.recipes, found.env);
            this.publish_slots(cx);
            Ok(())
        });
    }

    /// The palette is per view, and which views are open the host knows.
    fn publish_slots(&self, cx: &mut Cx<Self>) {
        let views: Vec<ViewId> = cx.views().into_iter().map(|(id, _)| id).collect();
        for v in views { cx.view(v).commands_enabled(&self.slots()); }
    }

    /// An order for the graph: what was asked for goes into the plan together
    /// with everything it waits for, and `advance` starts whatever has its
    /// dependencies closed (4.3).
    fn start(&mut self, ids: &[String], cx: &mut Cx<Self>) -> Result<()> {
        for id in ids {
            self.plan.want.extend(self.closure(id));
            self.plan.done.remove(id);
            self.plan.failed.remove(id);
            self.plan.skipped.remove(id);
        }
        self.advance(cx)
    }

    fn advance(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        // A failure cuts the whole branch: whoever waited for the fallen is
        // marked skipped rather than left hanging. History is not touched —
        // a recipe that never ran has no output to save and no run to name.
        let dead: Vec<String> = self.plan.want.iter().filter(|id| self.blocked(id)).cloned().collect();
        for id in dead {
            self.plan.want.remove(&id);
            self.plan.skipped.insert(id);
        }
        let ready: Vec<String> = self.plan.want.iter()
            .filter(|id| !self.is_running(id) && self.deps(id).all(|d| self.plan.done.contains(d)))
            .cloned().collect();
        for id in ready { self.launch(&id, cx)?; }
        Ok(())
    }

    fn launch(&mut self, id: &str, cx: &mut Cx<Self>) -> Result<()> {
        let r = self.recipe(id)?.clone();
        // Output never enters the plugin. The live tab watches the journal
        // channel of the process — the host opens one always, one for every
        // window (4.7) — and `.ring` is how long it is (4.2). The file is there
        // for what a channel cannot do: outlive the process and the daemon, so
        // that history can show the saved output (4.6).
        //
        // The run is named by the host, and the host hands that name out at
        // `start`, by which time the sink has to point somewhere. So the live
        // file is named after the recipe — one recipe never runs twice at
        // once — and takes its final name when the process is gone.
        let live = self.logs.join(format!("{}.live", slug(&r.id)));
        let proc = cx.process()
            .spawn(cmd(&self.cfg.shell).args(["-lc", &r.line]).cwd(&self.root).envs(self.env()))
            .stdin()                                   // the "to stdin" field lives in the log (4.4)
            .output(Sink::File(&live).cap(mb(self.cfg.log_mb)))   // one file, one sink
            .ring(RING)                                // 4.2: what the live tab keeps
            .overflow(Overflow::DropOldest)            // a log is not a protocol: dropping old is fine
            .group()                                   // a cancel reaches the children of `sh`
            .label(&r.name)
            .start()?
            .proc;
        let id = proc.id();
        self.running.insert(id, Run { recipe: r.id, proc, started: cx.now(), live });
        Ok(())
    }

    /// A cancel is honest: SIGTERM to the group, SIGKILL three seconds later.
    /// The output is read to the end by the host, and `cancelled` is counted by
    /// the host too — exit 143 does not turn into "failed" (4.3).
    fn cancel(&mut self, run: ProcId, cx: &mut Cx<Self>) -> Result<()> {
        let Some(r) = self.running.get(&run) else { return Ok(()) };
        r.proc.signal(Signal::Term)?;
        cx.timer().after(ms(3_000), Alarm::Kill(run));
        Ok(())
    }

    /// "Retry failed": the plan remembers who fell over, and the branch goes
    /// again from there.
    fn retry(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        let failed: Vec<String> = self.plan.failed.drain().collect();
        self.start(&failed, cx)
    }

    fn stdin(&self, run: ProcId, text: &str) -> Result<()> {
        let Some(run) = self.running.get(&run) else { return Ok(()) };
        run.proc.write(format!("{text}\n").as_bytes())?;
        Ok(())
    }

    fn exited(&mut self, proc: Proc, exit: Exit, cx: &mut Cx<Self>) -> Result<()> {
        let id = proc.id();
        let Some(run) = self.running.remove(&id) else { return Ok(()) };   // not one of ours
        cx.timer().cancel(Alarm::Kill(id));                                // no escalation needed now
        // A spawned run carries no deadline, so `TimedOut` cannot arrive here;
        // it is read as a cancel rather than left as a branch nobody reaches.
        let (status, code) = match exit.outcome() {
            Outcome::Ok => (Status::Ok, Some(0)),
            Outcome::Failed(code) => (Status::Failed, code),
            Outcome::Cancelled | Outcome::TimedOut => (Status::Cancelled, None),
        };
        let recipe = run.recipe.clone();
        match status {
            Status::Ok => self.plan.done.insert(recipe.clone()),
            _ => self.plan.failed.insert(recipe.clone()),
        };
        self.plan.want.remove(&recipe);
        self.remember(run, id, status, code, cx)?;
        self.advance(cx)?;
        // A change that landed mid-run waited for it: run the recipe again (4.5).
        if self.again.remove(&recipe) { self.start(&[recipe], cx)?; }
        Ok(())
    }

    /// History on disk: the last KEEP entries and as many log files. The extra
    /// ones are deleted here and only here — otherwise the folder grows quietly
    /// and forever (4.6).
    fn remember(&mut self, run: Run, id: ProcId, status: Status, code: Option<i32>,
                cx: &mut Cx<Self>) -> Result<()> {
        let log = self.logs.join(format!("run-{id}.log"));
        std::fs::rename(&run.live, &log)?;          // the run takes the name the host gave it
        let name = self.recipe(&run.recipe).map(|r| r.name.clone()).unwrap_or_else(|_| run.recipe.clone());
        // Process ids start over when the daemon does: an old entry holding the
        // id of the run we have just replaced would give the table two rows
        // under one key, and the differ would quietly keep the last.
        self.history.retain(|h| h.run != id);
        self.history.insert(0, Entry { run: id, name, started: run.started,
                                       took: cx.now() - run.started, status, code, log });
        for old in self.history.split_off(KEEP.min(self.history.len())) {
            // A log the person removed by hand is not worth a banner.
            std::fs::remove_file(&old.log).ok();
        }
        cx.store().set(HISTORY, &self.history)
    }

    /// Switch watch on for a recipe, off for the same one, or off for any. The
    /// handle is the watcher: putting a new one in place stops the old.
    fn set_watch(&mut self, id: Option<String>, cx: &mut Cx<Self>) -> Result<()> {
        let same = matches!((&self.watch, &id), (Some((_, a)), Some(b)) if a == b);
        let Some(id) = id.filter(|_| !same) else { self.watch = None; return Ok(()) };
        let globs = self.cfg.watch.get(&id).cloned().unwrap_or_else(|| vec!["**/*".into()]);
        let w = cx.watch(&self.root).include(globs).debounce(ms(300)).start()?;
        self.watch = Some((w, id));
        Ok(())
    }

    /// The 300 ms debounce and the batching are already done by the host: there
    /// is no coalescing of our own here (4.5).
    fn changed(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        let Some(id) = self.watch.as_ref().map(|(_, id)| id.clone()) else { return Ok(()) };
        // A change that lands mid-run is not dropped: the recipe is queued and
        // started again when the run it would have interrupted is over.
        if self.is_running(&id) { self.again.insert(id); return Ok(()) }
        self.start(&[id], cx)
    }

    /// "In a terminal": the same command, but as a molf session — with its own
    /// tab, its own input and a life that outlasts the panel (4.2).
    fn terminal(&mut self, id: &str, view: ViewId, cx: &mut Cx<Self>) -> Result<()> {
        let line = self.recipe(id)?.line.clone();
        let s = cx.sessions()
            .create(cmd(&self.cfg.shell).args(["-lc", &line]).cwd(&self.root).envs(self.env()))
            .tag("runner", id)
            .start()?;
        cx.view(view).reveal_session(s);       // into its own window, not somebody else's
        Ok(())
    }

    /// The order of the favourites is the layout of the nine slots, which is
    /// why it is stored next to the project and outlives a daemon restart (4.1).
    fn favourite(&mut self, id: &str, cx: &mut Cx<Self>) -> Result<()> {
        match self.fav.iter().position(|x| x == id) {
            Some(i) => { self.fav.remove(i); }
            None if self.fav.len() < FAV_SLOTS => self.fav.push(id.to_string()),
            None => return Ok(()),
        }
        self.publish_slots(cx);
        cx.store().set(&fav_key(&self.root), &self.fav)
    }

    fn slot(&mut self, n: u8, cx: &mut Cx<Self>) -> Result<()> {
        let Some(i) = (n as usize).checked_sub(1) else { return Ok(()) };
        let Some(r) = self.fav.get(i).cloned() else { return Ok(()) };
        self.start(&[r], cx)
    }

    /// Variables: the project's `.env`, and the settings on top of it. A
    /// setting is an explicit decision by a person, `.env` is a default of the
    /// repository (4.4).
    fn env(&self) -> Vec<(String, String)> {
        let mut e = self.dotenv.clone();
        e.extend(self.cfg.env.iter().map(|(k, v)| (k.clone(), v.clone())));
        e
    }

    /// A recipe together with everything it waits for.
    fn closure(&self, id: &str) -> HashSet<String> {
        let mut seen = HashSet::from([id.to_string()]);
        let mut queue = vec![id.to_string()];
        while let Some(id) = queue.pop() {
            for d in self.deps(&id) {
                if seen.insert(d.clone()) { queue.push(d.clone()); }
            }
        }
        seen
    }

    /// Through the closure rather than by walking the edges: a cycle in a
    /// justfile would hang the walk, and `closure` has already flattened it
    /// into a set.
    fn blocked(&self, id: &str) -> bool {
        self.closure(id).iter().any(|d| d != id && self.plan.failed.contains(d))
    }
    fn deps(&self, id: &str) -> impl Iterator<Item = &String> {
        self.recipes.iter().find(|r| r.id == id).map(|r| r.deps.iter()).unwrap_or_default()
    }
    fn recipe(&self, id: &str) -> Result<&Recipe> {
        self.recipes.iter().find(|r| r.id == id).ok_or(Error::invalid("no such recipe"))
    }
    fn entry(&self, key: &str) -> Option<&Entry> { self.history.iter().find(|h| h.run.to_string() == key) }
    fn is_running(&self, id: &str) -> bool { self.running.values().any(|r| r.recipe == id) }
    fn run_ids(&self) -> Vec<ProcId> { self.running.keys().copied().collect() }
    fn slots(&self) -> Vec<Act> { (1..=self.fav.len()).map(|n| Act::Slot(n as u8)).collect() }
    /// The groups that exist are exactly those something was found in. Recipes
    /// arrive source by source, so `dedup` is enough.
    fn groups(&self) -> Vec<String> {
        let mut g: Vec<String> = self.recipes.iter().map(|r| r.group.clone()).collect();
        g.dedup();
        g
    }
}

impl Plan {
    fn knows(&self, id: &str) -> bool {
        self.want.contains(id) || self.done.contains(id)
            || self.failed.contains(id) || self.skipped.contains(id)
    }
    fn status(&self, id: &str, running: &HashMap<ProcId, Run>) -> Status {
        if running.values().any(|r| r.recipe == id) { return Status::Running }
        if self.failed.contains(id) { return Status::Failed }
        if self.done.contains(id) { return Status::Ok }
        if self.want.contains(id) { return Status::Queued }
        Status::Skipped
    }
}

/// The recipe list is single-select, so a row action means exactly one recipe;
/// the host puts the row under the cursor into `rows` when nothing is selected.
fn picked(rows: &[String]) -> Option<&str> { rows.first().map(String::as_str) }

/// Favourites are per project, so the document is named after the project.
fn fav_key(root: &Path) -> String { format!("fav:{}", slug(&root.to_string_lossy())) }

#[derive(Serialize, Deserialize)] struct Found { recipes: Vec<Recipe>, env: Vec<(String, String)> }
#[derive(Deserialize)] struct JustDump { recipes: BTreeMap<String, JustRecipe> }
#[derive(Deserialize)] struct JustRecipe { doc: Option<String>, private: bool, dependencies: Vec<JustDep> }
#[derive(Deserialize)] struct JustDep { recipe: String }
#[derive(Deserialize)] struct Package { #[serde(default)] scripts: BTreeMap<String, String> }

#[molf::job]
fn discover(cx: &JobCx, root: PathBuf) -> Result<Found> {
    let mut rs: Vec<Recipe> = vec![];
    // `just` describes itself: a parser of our own would trip over parameters,
    // attributes, `set shell` and private recipes, and `--dump` does not.
    let dump = cx.process().run(cmd("just").args(["--dump", "--dump-format", "json"]).cwd(&root)).wait()?;
    if matches!(dump.outcome(), Outcome::Ok) {
        let j: JustDump = serde_json::from_slice(&dump.stdout)?;
        rs.extend(j.recipes.into_iter().filter(|(_, r)| !r.private).map(|(name, r)| Recipe {
            id: format!("just:{name}"), line: format!("just {name}"), group: "just".into(),
            deps: r.dependencies.iter().map(|d| format!("just:{}", d.recipe)).collect(),
            doc: r.doc, name }));
    }
    if let Ok(text) = std::fs::read_to_string(root.join("package.json")) {
        let pkg: Package = serde_json::from_str(&text)?;
        rs.extend(pkg.scripts.into_iter().map(|(name, line)| Recipe {
            id: format!("npm:{name}"), line: format!("npm run {name}"), group: "npm".into(),
            deps: vec![], doc: Some(line), name }));
    }
    // Make targets are parsed crudely — the task asks for that. The honest way,
    // `make -pn`, means parsing the whole make database and running its
    // conditionals.
    if let Ok(text) = std::fs::read_to_string(root.join("Makefile")) {
        rs.extend(make_targets(&text).map(|name| Recipe {
            id: format!("make:{name}"), line: format!("make {name}"), group: "make".into(),
            deps: vec![], doc: None, name }));
    }
    if root.join("Cargo.toml").exists() {
        rs.extend(["build", "test", "clippy"].map(|c| Recipe {
            id: format!("cargo:{c}"), name: c.into(), line: format!("cargo {c}"),
            group: "cargo".into(), deps: vec![], doc: None }));
    }
    Ok(Found { recipes: rs, env: dotenv(&root.join(".env")) })
}

fn make_targets(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines()
        .filter(|l| !l.starts_with([' ', '\t', '.', '#']))
        .filter_map(|l| l.split_once(':'))
        .filter(|(name, rest)| !rest.starts_with('=') && name.chars().all(|c| c.is_alphanumeric() || "-_".contains(c)))
        .map(|(name, _)| name.to_string())
}

fn dotenv(path: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(path).unwrap_or_default().lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        .collect()
}

fn short(id: &str) -> &str { id.split_once(':').map_or(id, |(_, n)| n) }
fn slug(s: &str) -> String { s.replace(['/', '\\', ' ', ':'], "-") }
