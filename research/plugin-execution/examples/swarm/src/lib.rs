//! swarm — a task queue for coding agents: one worktree per task, one session
//! per task, and a watch kept on the ones that stopped moving. The
//! requirement-to-code map is in README.md.

use molf::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

molf::messages!("i18n");

const RUNS: &str = "runs";   // one document in the plugin state store
const TAIL: u32 = 20;

#[derive(Settings)] struct Cfg { max_parallel: usize, stuck_after: Span, base: String, worktrees: PathBuf }

/// Action identifiers are a type, not a string. A manifest command and a panel
/// button that mean the same thing carry the same `Act` and land in one branch.
#[derive(Act)] enum Act { Add, Start, Report, StopAll, Stop, Show, Accept, Reject, Delete, Reply, Edit }

/// Timers. `Kill` carries the task it escalates, so the branch that fires can
/// never address a different one.
#[derive(Tag)] enum Alarm { Sweep, Kill(String) }

/// Idempotency keys for the destructive commands: a generation that dies
/// mid-way gets the recorded outcome instead of doing the work twice.
#[derive(Tag)] enum Once { Worktree(String), Merge(String), Drop(String) }

/// Part identifiers. A card, its tail and its two forms belong to a task, so
/// the task id travels inside the identifier instead of being parsed back out
/// of a string.
#[derive(Tag)] enum Part { Queue, Add, Card(String), Tail(String), Reply(String), Edit(String) }

/// A task lives in `tasks.yaml`: the file is written both by hand and by the
/// panel's form, so it is the source of truth rather than a copy of a queue
/// held in the plugin's memory.
#[derive(Clone, Serialize, Deserialize)]
struct Task { id: String, title: String, prompt: String, branch: String, agent: String,
              #[serde(default)] fresh: bool }

/// How far a task has got. The session id is not written here: after a daemon
/// restart it is a different number, while the `swarm=<id>` tag is the same.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Run { state: State, since: Moment, diffstat: String,
             #[serde(skip)] session: Option<SessionId>, #[serde(skip)] tail: Option<Channel> }

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum State { #[default] Queued, Starting, Running, Waiting, Stuck, Stopping, Done, Merged, Failed, Cancelled }

impl State {
    /// Label, tone and actions in one table: a label derived from the name of
    /// the variant is forbidden (L4.2), and two tables drift apart one day.
    fn face(self) -> (Message, Tone, &'static [Act]) {
        match self {
            State::Queued    => (m!(st_queued),    Tone::Dim,     &[Act::Stop, Act::Delete]),
            State::Starting  => (m!(st_starting),  Tone::Normal,  &[Act::Stop, Act::Show]),
            State::Running   => (m!(st_running),   Tone::Accent,  &[Act::Stop, Act::Show]),
            State::Waiting   => (m!(st_waiting),   Tone::Normal,  &[Act::Stop, Act::Show]),
            State::Stuck     => (m!(st_stuck),     Tone::Warning, &[Act::Stop, Act::Show]),
            State::Stopping  => (m!(st_stopping),  Tone::Dim,     &[Act::Show]),
            State::Done      => (m!(st_done),      Tone::Success, &[Act::Accept, Act::Reject, Act::Show]),
            State::Merged    => (m!(st_merged),    Tone::Success, &[Act::Delete]),
            State::Failed    => (m!(st_failed),    Tone::Danger,  &[Act::Reject, Act::Delete]),
            State::Cancelled => (m!(st_cancelled), Tone::Dim,     &[Act::Accept, Act::Reject, Act::Delete]),
        }
    }
    /// Takes a slot out of `max_parallel`.
    fn busy(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Waiting | Self::Stuck | Self::Stopping)
    }
}

#[molf::plugin]
struct Swarm {
    /// The queue belongs to the project, not to the window: the root comes
    /// from the first view, and a second window sees the same queue (3.5).
    root: Option<PathBuf>,
    /// The handle is the watcher: putting a new one here drops the old, and
    /// the watch it held stops with it.
    watch: Option<WatchId>,
    tasks: Vec<Task>,
    runs: HashMap<String, Run>,
    cfg: Cfg,
}

impl Plugin for Swarm {
    fn new(cx: &mut Cx<Self>) -> Self {
        // One ticker for the whole plugin: "stuck" is a property of the clock
        // rather than of an event, and a timer per waiting agent would have to
        // be rearmed on every breath the agent takes.
        cx.timer().every(ms(30_000), Alarm::Sweep);
        Self { root: None, watch: None, tasks: vec![], runs: HashMap::new(), cfg: cx.settings() }
    }

    fn update(&mut self, ev: Event, cx: &mut Cx<Self>) -> Result<()> {
        match ev {
            Event::Host(HostEvent::Started { .. }) => self.adopt(cx)?,   // a panic, new code or a daemon restart
            Event::Host(HostEvent::Config) => { self.cfg = cx.settings(); self.pump(cx)?; }
            Event::View { view, event } => match event {
                ViewEvent::Opened { context } => self.open(&context, cx)?,
                ViewEvent::Action { id: Act::Start, .. } => self.pump(cx)?,
                ViewEvent::Action { id: Act::StopAll, .. } => for t in self.ids() { self.stop(&t, cx)?; },
                ViewEvent::Action { id: Act::Report, .. } => self.report(cx),
                ViewEvent::Action { id: Act::Stop, rows, .. } =>
                    if let Some(t) = picked(&rows) { self.stop(t, cx)? },
                ViewEvent::Action { id: Act::Accept, rows, .. } =>
                    if let Some(t) = picked(&rows) { self.settle(t, true, cx)? },
                ViewEvent::Action { id: Act::Reject, rows, .. } =>
                    if let Some(t) = picked(&rows) { self.settle(t, false, cx)? },
                ViewEvent::Action { id: Act::Delete, rows, .. } =>
                    if let Some(t) = picked(&rows) { self.delete(t, cx)? },
                // The view arrives with the action, so "show" lands in the window
                // it was pressed in, for free (3.5).
                ViewEvent::Action { id: Act::Show, rows, .. } =>
                    if let Some(s) = picked(&rows).and_then(|t| self.session(t)) { cx.view(view).reveal_session(s) },
                ViewEvent::Moved { key, before, .. } => { self.reorder(&key, before.as_deref()); self.write_tasks(cx)?; }
                ViewEvent::Submit { part, fields, .. } => self.submit(view, part, &fields, cx)?,
                // The panel was closed and the queue is untouched: an agent works
                // for a person, not for a window (3.6).
                ViewEvent::Closed => {}
                _ => {}
            },
            Event::Watch { event: WatchEvent::Changed { .. }, .. } => self.reload(cx)?,   // tasks.yaml was edited from outside
            // Only sessions this plugin created arrive here; the queue never
            // watches anyone else's agents, so the shared `agents` stream is
            // not imported.
            Event::Session { session, event: SessionEvent::Agent { state, source } } =>
                self.agent(session, state, source, cx)?,
            Event::Timer(Alarm::Sweep) => self.sweep(cx)?,
            Event::Timer(Alarm::Kill(id)) => self.kill(&id, cx)?,
            _ => {}
        }
        Ok(())
    }

    fn render(&self, _view: &View, ui: &mut Ui) {
        // Order does not matter: references are resolved at `commit`, and a
        // part missing from this snapshot is dropped by the SDK.
        for t in &self.tasks { self.card(t, ui); }
        ui.list(Part::Queue)
            .reorder().select(Select::Single).search()   // 3.1: order by mouse, answer by `moved`
            .actions([act(Act::Add, m!(add_task)).form(Part::Add).at(PART | EMPTY),
                      act(Act::Start, m!(start_queue)), act(Act::Report, m!(export_report)),
                      act(Act::StopAll, m!(stop_all)).danger().confirm(m!(stop_all_q)),
                      act(Act::Stop, m!(stop)).confirm(m!(stop_q)).at(ROW),
                      act(Act::Show, m!(show_session)).key("enter").at(ROW),
                      act(Act::Accept, m!(accept)).confirm(m!(accept_q)).at(ROW),
                      act(Act::Reject, m!(reject)).danger().confirm(m!(reject_q)).at(ROW),
                      act(Act::Delete, m!(delete)).danger().confirm(m!(delete_q)).at(ROW)])
            .empty(m!(queue_empty))
            .rows(self.tasks.iter().map(|t| {
                let r = self.run(&t.id);
                let (msg, tone, acts) = r.state.face();
                row(&t.id).title(d!(&t.title)).subtitle(msg).tone(tone).actions(acts)
                    .chips([d!(&t.agent), d!(&t.branch)])
                    .moment(r.since)                  // "stuck for 12 minutes" is assembled by the host
                    .detail(Part::Card(t.id.clone()))
            }));
        ui.form(Part::Add, fields(None));
        ui.root(Part::Queue);
    }
}

impl Swarm {
    /// A task card. The forms live here too: `submit` has a part but no row,
    /// so the addressee is visible from the name of the part.
    fn card(&self, t: &Task, ui: &mut Ui) {
        let r = self.run(&t.id);
        // 3.4: twenty lines of the session's screen. The ring lives in the
        // host, and not one line of output ends up in the snapshot.
        if let Some(ch) = r.tail { ui.log(Part::Tail(t.id.clone())).channel(ch).follow().search(); }
        ui.form(Part::Reply(t.id.clone()), [field::multiline("text", m!(f_reply), 4).required()]);
        ui.form(Part::Edit(t.id.clone()), fields(Some(t)));
        ui.detail(Part::Card(t.id.clone())).title(d!(&t.title))
            .pair(m!(p_worktree), d!(self.dir(t).display()))
            .pair(m!(p_diff), d!(&r.diffstat))
            .body(r.tail.map(|_| Part::Tail(t.id.clone())))
            .actions([act(Act::Reply, m!(reply)).form(Part::Reply(t.id.clone())),
                      act(Act::Edit, m!(edit)).form(Part::Edit(t.id.clone()))]);
    }

    /// After a change of generation two sources rebuild the picture: the store
    /// holds the tasks and how far they got, the session tags hold the live
    /// agents (3.2).
    ///
    /// `HostEvent::Started { resources }` reports what the host already did with
    /// everything that took a `.tag()`. Sessions are labelled differently — by
    /// a key and a value — so they are found through the session list; nothing
    /// here restarts or adopts by hand, it only reads what is alive.
    fn adopt(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        self.runs = cx.store().get(RUNS)?;
        for s in cx.sessions().list() {
            let Some(id) = s.tag("swarm") else { continue };
            let run = self.runs.entry(id.to_string()).or_default();
            (run.session, run.tail) = (Some(s.id), Some(cx.sessions().tail_channel(s.id, TAIL)?));
        }
        // Whoever's session did not survive goes back into the queue: the
        // worktree is still where it was.
        for r in self.runs.values_mut() { if r.state.busy() && r.session.is_none() { r.state = State::Queued } }
        self.pump(cx)
    }

    fn open(&mut self, ctx: &Context, cx: &mut Cx<Self>) -> Result<()> {
        let Some(root) = ctx.project_root() else { return Ok(()) };
        if self.root.as_deref() == Some(root) { return Ok(()) }
        self.root = Some(root.to_path_buf());
        // Batching and the debounce are the host's. The previous watcher, if
        // there was one, stops as its handle is replaced.
        self.watch = Some(cx.watch(root).include(["tasks.yaml"]).debounce(ms(300)).start()?);
        self.reload(cx)
    }

    fn reload(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        let text = std::fs::read_to_string(self.root()?.join("tasks.yaml")).unwrap_or_default();
        self.tasks = serde_yaml_ng::from_str(&text)?;
        self.pump(cx)
    }

    /// The queue moves here and only here: one place decides who is let in, so
    /// `max_parallel` cannot be walked around by a second place that starts
    /// agents.
    fn pump(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        let busy = self.runs.values().filter(|r| r.state.busy()).count();
        let mut free = self.cfg.max_parallel.saturating_sub(busy);
        for i in 0..self.tasks.len() {
            if free == 0 { break }
            if self.run(&self.tasks[i].id).state != State::Queued { continue }
            let t = self.tasks[i].clone();           // the clone releases the borrow of `self`
            self.run_mut(&t.id).state = State::Starting;
            free -= 1;
            if !t.fresh { self.agent_up(&t.id, cx)?; continue }
            let (id, dir) = (t.id.clone(), self.dir(&t));
            // `once` is an idempotency key: should the generation die between
            // the worktree and the session, the next one gets the recorded
            // outcome instead of a second worktree (3.2).
            cx.process()
                .run(cmd("git").args(["worktree", "add", "-b", &t.branch, &path(&dir), &self.cfg.base])
                     .cwd(self.root()?))
                .once(Once::Worktree(t.branch.clone())).timeout(ms(30_000)).label("git worktree add")
                // The error is not retold: `Err` from `then` travels to the
                // plugin journal and to the panel banner on its own, and the
                // queue row turns red through its state.
                .then(move |this, cx, out| match out?.check() {
                    Ok(_) => this.agent_up(&id, cx),
                    Err(e) => { this.run_mut(&id).state = State::Failed; Err(e) }
                });
        }
        self.flush(cx)
    }

    fn agent_up(&mut self, id: &str, cx: &mut Cx<Self>) -> Result<()> {
        let t = self.task(id)?.clone();
        let s = cx.sessions().create(cmd(&t.agent).cwd(self.dir(&t)))
            .tag("swarm", &t.id).reuse()             // a live session with this tag comes back
            .start()?;
        cx.sessions().send_text(s, &t.prompt).submit()?;
        let (now, ch) = (cx.now(), cx.sessions().tail_channel(s, TAIL)?);
        let run = self.run_mut(id);
        (run.session, run.tail, run.state, run.since) = (Some(s), Some(ch), State::Running, now);
        self.flush(cx)
    }

    /// Stopping is polite first: Ctrl-C to the agent, hard five seconds later
    /// (3.6). The row stays in "stopping" until the agent answers — "cancelled"
    /// is what happened, not what was asked for.
    fn stop(&mut self, id: &str, cx: &mut Cx<Self>) -> Result<()> {
        let Some(s) = self.session(id) else { return Ok(()) };
        cx.sessions().send_signal(s, Signal::Int)?;
        cx.timer().after(ms(5_000), Alarm::Kill(id.to_string()));
        let now = cx.now();
        let run = self.run_mut(id);
        (run.state, run.since) = (State::Stopping, now);
        self.flush(cx)
    }

    /// The five seconds are up. Only a task that is still asking to stop is
    /// killed: had it been restarted meanwhile, the session behind the id is a
    /// new one and killing it would be killing the wrong agent.
    fn kill(&mut self, id: &str, cx: &mut Cx<Self>) -> Result<()> {
        if self.run(id).state != State::Stopping { return Ok(()) }
        if let Some(s) = self.session(id) { cx.sessions().close(s).force()?; }
        let now = cx.now();
        let run = self.run_mut(id);
        (run.state, run.since, run.session, run.tail) = (State::Cancelled, now, None, None);
        self.flush(cx)
    }

    /// Deleting a task has to undo it. A live agent and a worktree left behind
    /// outlive the row that owned them, and the next `adopt` would resurrect
    /// the task from the tag of its own session (3.1).
    fn delete(&mut self, id: &str, cx: &mut Cx<Self>) -> Result<()> {
        let t = self.task(id)?.clone();
        if let Some(s) = self.session(id) { cx.sessions().close(s).force()?; }
        cx.timer().cancel(Alarm::Kill(t.id.clone()));
        if t.fresh {
            cx.process()
                .run(cmd("git").args(["worktree", "remove", "--force", &path(&self.dir(&t))])
                     .cwd(self.root()?))
                .once(Once::Drop(t.branch.clone())).timeout(ms(60_000)).label("git worktree remove")
                .then(|_, _, out| { out?.check()?; Ok(()) });
        }
        self.tasks.retain(|x| x.id != t.id);
        self.runs.remove(&t.id);
        self.write_tasks(cx)
    }

    fn agent(&mut self, s: SessionId, state: AgentState, source: AgentSource, cx: &mut Cx<Self>) -> Result<()> {
        let found = self.runs.iter().find(|(_, r)| r.session == Some(s)).map(|(i, _)| i.clone());
        let Some(id) = found else { return Ok(()) };              // deleted before the agent answered
        // Where the state came from is worth a line: a hook that reported and
        // a heuristic that guessed are not the same evidence.
        log::debug!(target: "agent", "{id}: {state:?} from {source:?}");
        let stopping = self.run(&id).state == State::Stopping;
        let now = cx.now();
        let run = self.run_mut(&id);
        (run.state, run.since) = (next_state(state, stopping), now);
        if stopping && run.state != State::Stopping {
            // The agent heard Ctrl-C, so the escalation is off: five seconds
            // later it would have killed whatever session the task holds then.
            cx.timer().cancel(Alarm::Kill(id.clone()));
        }
        if self.run(&id).state != State::Done { return self.flush(cx) }
        let (dir, base) = (self.dir(self.task(&id)?), self.cfg.base.clone());
        cx.process().run(cmd("git").args(["diff", "--stat", &base]).cwd(dir)).timeout(ms(10_000))
            .then(move |this, cx, out| {
                this.run_mut(&id).diffstat = out?.stdout_text();
                this.pump(cx)                         // a slot came free: let the next one in
            });
        self.flush(cx)
    }

    /// The only watchman of the stuck: it walks the queue twice a minute and
    /// looks at the clock, not at events.
    fn sweep(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        let now = cx.now();
        for t in &self.tasks {
            let Some(run) = self.runs.get_mut(&t.id) else { continue };
            if run.state == State::Waiting && now - run.since > self.cfg.stuck_after {
                run.state = State::Stuck;             // one transition, so one notification
                cx.shell().notify(Tone::Warning, m!(stuck, task = t.title.clone()));
            }
        }
        self.flush(cx)
    }

    /// "Accept" merges the branch, "reject" removes the worktree. Both destroy
    /// something and both go under `once`: after a panic mid-way there will be
    /// no second merge (3.3).
    fn settle(&mut self, id: &str, accept: bool, cx: &mut Cx<Self>) -> Result<()> {
        let (t, root) = (self.task(id)?.clone(), self.root()?.to_path_buf());
        let (c, key) = match accept {
            true => (cmd("git").args(["merge", "--no-ff", &t.branch]).cwd(&root),
                     Once::Merge(t.branch.clone())),
            false => (cmd("git").args(["worktree", "remove", "--force", &path(&self.dir(&t))]).cwd(&root),
                      Once::Drop(t.branch.clone())),
        };
        let id = id.to_string();
        cx.process().run(c).once(key).timeout(ms(60_000)).label("git").then(move |this, cx, out| {
            if let Err(e) = out?.check() { this.run_mut(&id).state = State::Failed; return Err(e) }
            this.run_mut(&id).state = if accept { State::Merged } else { State::Cancelled };
            this.flush(cx)
        });
        Ok(())
    }

    /// Forms: `Add` is one per panel, `Edit` and `Reply` belong to a task, and
    /// the task id rides inside the part identifier.
    fn submit(&mut self, view: ViewId, part: Part, f: &Fields, cx: &mut Cx<Self>) -> Result<()> {
        match part {
            Part::Reply(id) => self.reply(&id, f, cx),
            Part::Add => self.save_task(view, None, f, cx),
            Part::Edit(id) => self.save_task(view, Some(id), f, cx),
            _ => Ok(()),
        }
    }

    /// An answer clears "stuck": the person told the agent what it was waiting
    /// for. The session is untouched — "stuck" is a label of ours, not an act
    /// upon the agent.
    fn reply(&mut self, id: &str, f: &Fields, cx: &mut Cx<Self>) -> Result<()> {
        let Some(s) = self.session(id) else { return Ok(()) };
        cx.sessions().send_text(s, f.get("text")).submit()?;
        let now = cx.now();
        let run = self.run_mut(id);
        (run.state, run.since) = (State::Running, now);
        self.flush(cx)
    }

    fn save_task(&mut self, view: ViewId, id: Option<String>, f: &Fields, cx: &mut Cx<Self>) -> Result<()> {
        let t = Task { id: id.clone().unwrap_or_else(|| slug(f.get("branch"))),
                       title: f.get("title").into(), prompt: f.get("prompt").into(),
                       branch: f.get("branch").into(), agent: f.get("agent").into(),
                       fresh: f.flag("fresh") };
        // Field types were checked by the host; "such a branch already exists"
        // it cannot know, and the answer is needed now — that is `call` with a
        // deadline, not a round trip through `then`. The rejection goes to the
        // window that holds the form: the other window has no draft to keep.
        if id.is_none() {
            let git = cmd("git").args(["rev-parse", "--verify", &t.branch]).cwd(self.root()?);
            if matches!(cx.process().run(git).call(ms(300))?.outcome(), Outcome::Ok) {
                return cx.view(view).reject(Part::Add, [("branch", m!(branch_taken))]);
            }
        }
        match self.tasks.iter_mut().find(|x| x.id == t.id) {
            Some(old) => *old = t,
            None => self.tasks.push(t),
        }
        self.write_tasks(cx)
    }

    /// The report collects `git diff --stat` per task: the chain is long and
    /// blocking all the way through, which is exactly what the second instance
    /// is for (3.7).
    fn report(&mut self, cx: &mut Cx<Self>) {
        let rows = self.tasks.iter().map(|t| Row { title: t.title.clone(), branch: t.branch.clone(),
                                                   dir: self.dir(t), state: self.run(&t.id).state }).collect();
        cx.job(write_report, Report { root: self.root.clone(), base: self.cfg.base.clone(), rows })
            .then(|_, cx, done| {
                cx.shell().notify(Tone::Info, m!(report_written, path = path(&done?)));
                Ok(())
            });
    }

    fn reorder(&mut self, key: &str, before: Option<&str>) {
        let Some(from) = self.tasks.iter().position(|t| t.id == key) else { return };
        let t = self.tasks.remove(from);
        let to = before.and_then(|b| self.tasks.iter().position(|x| x.id == b)).unwrap_or(self.tasks.len());
        self.tasks.insert(to, t);
    }

    /// The watcher will see our own write and re-read the file. The echo is not
    /// muted: re-reading is idempotent, and a mute would lie the moment the
    /// person edits the file at the same time.
    fn write_tasks(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        write_atomic(&self.root()?.join("tasks.yaml"), serde_yaml_ng::to_string(&self.tasks)?.as_bytes())?;
        self.pump(cx)
    }

    /// Whole and atomic: half of `runs` is a lost link to sessions that are
    /// still alive, not "slightly stale state". The store writes one document
    /// through a temporary file, an fsync and a rename.
    fn flush(&self, cx: &mut Cx<Self>) -> Result<()> { cx.store().set(RUNS, &self.runs) }

    fn root(&self) -> Result<&Path> { self.root.as_deref().ok_or(Error::invalid("view has no project root")) }
    fn task(&self, id: &str) -> Result<&Task> { self.tasks.iter().find(|t| t.id == id).ok_or(Error::invalid("no such task")) }
    fn run(&self, id: &str) -> Run { self.runs.get(id).cloned().unwrap_or_default() }
    fn run_mut(&mut self, id: &str) -> &mut Run { self.runs.entry(id.to_string()).or_default() }
    fn session(&self, id: &str) -> Option<SessionId> { self.runs.get(id).and_then(|r| r.session) }
    fn ids(&self) -> Vec<String> { self.tasks.iter().map(|t| t.id.clone()).collect() }
    fn dir(&self, t: &Task) -> PathBuf {
        if t.fresh { self.cfg.worktrees.join(&t.branch) } else { self.root.clone().unwrap_or_default() }
    }
}

/// Ctrl-C was answered: the task is cancelled, not done. Nothing sets
/// "cancelled" when the stop is asked for — only when the agent says it
/// happened, and an agent that keeps waiting is still on its way out.
fn next_state(state: AgentState, stopping: bool) -> State {
    match (state, stopping) {
        (AgentState::Started, _) => State::Running,
        (AgentState::Waiting, true) => State::Stopping,
        (AgentState::Waiting, false) => State::Waiting,   // how long it waits is counted by `sweep`
        (AgentState::Done, true) => State::Cancelled,
        (AgentState::Done, false) => State::Done,
    }
}

/// The queue is single-select, so a row action means exactly one task; the host
/// puts the row under the cursor into `rows` when nothing is selected.
fn picked(rows: &[String]) -> Option<&str> { rows.first().map(String::as_str) }

#[derive(Serialize, Deserialize)] struct Report { root: Option<PathBuf>, base: String, rows: Vec<Row> }
#[derive(Serialize, Deserialize)] struct Row { title: String, branch: String, dir: PathBuf, state: State }

#[molf::job]
fn write_report(cx: &JobCx, req: Report) -> Result<PathBuf> {
    let mut md = String::from("# swarm\n\n| task | branch | state | diff |\n|---|---|---|---|\n");
    for r in &req.rows {
        let out = cx.process().run(cmd("git").args(["diff", "--stat", &req.base]).cwd(&r.dir)).wait()?;
        // The report is an artefact of the repository: it is read in review,
        // not in a panel, so an English literal rather than a catalogue key.
        let last = out.stdout_text().lines().last().unwrap_or("—").trim().to_string();
        md.push_str(&format!("| {} | `{}` | {:?} | {last} |\n", r.title, r.branch, r.state));
    }
    let path = req.root.ok_or(Error::invalid("view has no project root"))?.join("swarm-report.md");
    write_atomic(&path, md.as_bytes())?;
    Ok(path)
}

/// The only hand-written write left. `cx.store()` keeps the plugin's own
/// documents in the plugin's state folder; these two files belong to the
/// repository — `tasks.yaml` is edited by a person, the report is read in
/// review — so they are written where they belong, in the format they belong
/// in. Named deviation, see README.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_data()?;                      // a rename over bytes that are not on disk yet loses them
    Ok(std::fs::rename(&tmp, path)?)
}

fn fields(t: Option<&Task>) -> [Field; 5] {
    [field::line("title", m!(f_title)).required().value(t.map(|t| t.title.clone())),
     field::multiline("prompt", m!(f_prompt), 8).required().value(t.map(|t| t.prompt.clone())),
     field::line("branch", m!(f_branch)).required().value(t.map(|t| t.branch.clone())),
     field::select("agent", m!(f_agent), agents()).required().value(t.map(|t| t.agent.clone())),
     field::toggle("fresh", m!(f_fresh)).value(t.map(|t| t.fresh))]
}

/// Agent names are declared here, not assembled from identifiers (L4.2).
fn agents() -> [Choice; 3] {
    [choice("claude", m!(agent_claude)), choice("codex", m!(agent_codex)), choice("aider", m!(agent_aider))]
}

fn path(p: &Path) -> String { p.to_string_lossy().into_owned() }
fn slug(branch: &str) -> String { branch.replace(['/', ' '], "-") }
