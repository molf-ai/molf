//! `docker` — containers of a Docker engine, live.
//!
//! Transport is the `docker` CLI, not the Engine API over `/var/run/docker.sock`.
//! A guest has no unix sockets, and handing one out is not a small favour: write
//! access to that socket is root on the machine wearing a different hat. The CLI
//! brings `DOCKER_HOST`, contexts, TLS and `ssh://` with it, and costs one
//! process per stream — which the host was going to supervise anyway.
//!
//! Everything long-lived carries a tag. A tag is the identity of a stream across
//! plugin generations: after an update the host hands the same `docker events`
//! back instead of starting a second one.

use molf::prelude::*;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::mem::take;
use std::path::{Path, PathBuf};

molf::messages!("i18n");

/// A short container id, the way the CLI prints it.
type BoxId = String;

// -------------------------------------------------------------- identifiers

// Identifiers are types, not strings: the derive writes `Res::Log(id)` as
// `log:<id>` on the wire and reads it back. Nothing in this file assembles a
// prefix with `format!` or takes one off with `strip_prefix`, and a typo in an
// action id stops being something the compiler is happy to accept.

#[derive(Act)]
enum Act {
    Start, Stop, Restart, Remove, Shell, Logs,
    FromStart, CloseLog,
    ComposeUp, ComposeDown, ComposeLogs,
    Retry,
}

/// Process tags: the identity of a stream across plugin generations.
#[derive(Tag)] enum Res { Events, Stats, Compose, Log(BoxId) }
/// Timer tags.
#[derive(Tag)] enum Alarm { Redial }
/// Idempotency keys: one per destructive intent, not per attempt.
#[derive(Tag)] enum Once { Remove(BoxId) }
/// Part identifiers — the same namespace, so a pattern can name one.
#[derive(Tag)] enum Part { Boxes, Logs, Log(BoxId), Metrics, Compose, ComposeLog, Root }
/// Banner identifiers.
#[derive(Tag)] enum Notice { Engine }

// ---------------------------------------------------------------- settings

/// `plugins.docker.*`. Defaults live in the manifest schema, so the host can
/// show them before this code has ever run.
#[derive(Settings, Clone, Default, PartialEq)]
struct Cfg {
    /// `DOCKER_HOST`. Empty means "whatever the CLI decides".
    host: String,
    /// `docker --context <name>`. Empty means the current context.
    context: String,
    /// How many lines the host keeps per container log.
    log_lines: u32,
    /// Metrics window, seconds.
    window_s: u64,
}

// ------------------------------------------------------------------- model

#[derive(Clone, Copy, PartialEq, Eq)]
enum State { Created, Running, Paused, Restarting, Exited, Dead }

impl State {
    fn parse(s: &str) -> Self {
        match s {
            "running" => Self::Running, "paused" => Self::Paused, "restarting" => Self::Restarting,
            "exited" => Self::Exited, "dead" => Self::Dead, _ => Self::Created,
        }
    }
    /// The facet value on the wire: an identifier, never shown to anyone.
    fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created", Self::Running => "running", Self::Paused => "paused",
            Self::Restarting => "restarting", Self::Exited => "exited", Self::Dead => "dead",
        }
    }

    /// Both halves of the chip are declared next to the value. Deriving a
    /// label from an identifier is what makes a catalogue untranslatable.
    fn label(self) -> Message {
        match self {
            Self::Created => m!(state_created), Self::Running => m!(state_running),
            Self::Paused => m!(state_paused), Self::Restarting => m!(state_restarting),
            Self::Exited => m!(state_exited), Self::Dead => m!(state_dead),
        }
    }

    fn tone(self) -> Tone {
        match self {
            Self::Running => Tone::Success, Self::Restarting => Tone::Warning,
            Self::Dead => Tone::Danger, _ => Tone::Dim,
        }
    }
}

/// `status` is `Up 3 hours` as the CLI printed it, not a `moment`: the CLI
/// hands out a formatted local timestamp rather than an epoch, so the host
/// cannot say "3 minutes ago" in the reader's language. An honest cost of CLI.
struct Container { name: String, image: String, state: State, status: String }

/// A log tab: the lines live in the host's ring; we hold the handle that keeps
/// the stream alive and the channel the panel points at.
struct Logs { proc: Proc, channel: Channel, from_start: bool }

#[molf::plugin]
#[derive(Default)]
struct Docker {
    cfg: Cfg,
    boxes: BTreeMap<BoxId, Container>,
    events: Option<Proc>, stats: Option<Proc>, stats_for: Vec<BoxId>,
    metrics: BTreeMap<BoxId, (Series, Series)>,
    logs: BTreeMap<BoxId, Logs>, compose_log: Option<Channel>,
    /// Project root → the compose file in it, looked up once: `render` is a
    /// pure function of state and has no business touching the file system.
    compose: BTreeMap<PathBuf, Option<PathBuf>>,
    /// The one mirror of host state in this plugin: `docker stats` runs on the
    /// union of what every window picked, and a selection can only be read
    /// inside `render`, where that union cannot be assembled.
    picked: BTreeMap<ViewId, Vec<BoxId>>,
    backoff: Backoff,
    trouble: Option<String>,
}

// -------------------------------------------------------------------- loop

impl Plugin for Docker {
    fn new(cx: &mut Cx<Self>) -> Self {
        Self { cfg: cx.settings(), backoff: fresh_backoff(), ..Default::default() }
    }

    fn update(&mut self, ev: Event, cx: &mut Cx<Self>) -> Result<()> {
        match ev {
            // The host has already done what the tags declared. We take the
            // handles back and resync the list: events describe changes, never
            // the world that existed before we started listening.
            Event::Host(HostEvent::Started { resources, .. }) => {
                let live: Vec<Res> = resources.iter()
                    .filter(|r| r.state == Adopted::Alive).filter_map(|r| r.tag()).collect();
                for tag in live { self.reclaim(tag, cx); }
                self.connect(cx);
            }
            // ---- the engine speaks ------------------------------------------
            Event::Proc { proc, event: ProcEvent::Frame(frame) } if proc.tag() == Some(Res::Events) =>
                self.apply(serde_json::from_slice(frame.bytes())?, cx)?,
            Event::Proc { proc, event: ProcEvent::Frame(frame) } if proc.tag() == Some(Res::Stats) =>
                self.sample(frame, cx)?,
            // Frames dropped means the panel is lying about `docker stats`; say so
            // rather than let the chart look merely quiet.
            Event::Proc { proc, event: ProcEvent::Lagged { dropped, .. } } if proc.tag() == Some(Res::Stats) => {
                log::warn!(target: "stats", "dropped {dropped} stats frames");
                cx.clean();                 // a journal line is not a model change
            }
            // ---- the engine stops speaking ----------------------------------
            Event::Proc { proc, event: ProcEvent::Exited(exit) } if proc.tag() == Some(Res::Events) =>
                self.engine_gone(exit, cx),
            Event::Proc { proc, event: ProcEvent::Exited(_) } if proc.tag() == Some(Res::Stats) => {
                self.stats = None;
                self.stats_for.clear();
                self.restat(cx)?;           // the selection did not change; the process did
            }
            // A `docker logs -f` ends when its container does, and the tab stays:
            // the ring lives at the host, so a human can still read why the thing
            // died. Only "close tab" and a destroyed container take it away.
            Event::Proc { proc, event: ProcEvent::Exited(_) } if matches!(proc.tag(), Some(Res::Log(_))) => cx.clean(),
            Event::Timer(Alarm::Redial) => self.connect(cx),
            // ---- windows, and what a person presses in them -----------------
            // Everything that carries a `ViewId` arrives here and nowhere else,
            // so `view` is in hand for the whole match without being repeated
            // in every pattern.
            Event::View { view, event } => match event {
                ViewEvent::Opened { context } | ViewEvent::Context { context } => {
                    // The palette should not offer `compose up` where there is no file.
                    let on = context.project_root().is_some_and(|r| self.find_compose(r).is_some());
                    let cmds: &[Act] = if on { &[Act::ComposeUp, Act::ComposeDown] } else { &[] };
                    cx.view(view).commands_enabled(cmds);
                }
                ViewEvent::Closed => {
                    self.picked.remove(&view);
                    // Nobody looking means nothing should be paying for the streams.
                    if cx.views().is_empty() { self.teardown(cx)?; } else { self.restat(cx)?; }
                }
                // Metrics follow the selection, and the selection is per window.
                ViewEvent::Selection { part: Part::Boxes, keys } => {
                    self.picked.insert(view, keys);
                    self.restat(cx)?;
                }
                // `rows` always holds the row under the cursor when nothing is
                // selected, so "one container" and "six" are the same code.
                ViewEvent::Action { id: Act::Start, rows, .. } => self.lifecycle("start", rows, cx),
                ViewEvent::Action { id: Act::Stop, rows, .. } => self.lifecycle("stop", rows, cx),
                ViewEvent::Action { id: Act::Restart, rows, .. } => self.lifecycle("restart", rows, cx),
                // `confirm` already happened at the host: this arrives on the second
                // press or not at all, so there is no half-confirmed state to hold.
                ViewEvent::Action { id: Act::Remove, rows, .. } => self.remove(rows, cx),
                // A shell is a session, not a process: it wants a PTY, a tab and a
                // home. `reuse` means the second press lands on the first tab.
                ViewEvent::Action { id: Act::Shell, rows, .. } => self.shell(view, rows, cx)?,
                ViewEvent::Action { id: Act::Logs, rows, .. } =>
                    for id in &rows { self.open_log(id, false, cx)?; },
                // "From the beginning" is a new `docker logs` without `--tail`; the
                // host's ring keeps whatever fits and the panel scrolls it.
                ViewEvent::Action { part: Part::Log(c), id: Act::FromStart, .. } => {
                    self.close_log(&c)?;
                    self.open_log(&c, true, cx)?;
                }
                ViewEvent::Action { part: Part::Log(c), id: Act::CloseLog, .. } => self.close_log(&c)?,
                // The same three verbs reach us from the panel and from the palette.
                // A manifest command with this id is the same intent and arrives
                // here with no rows, so there is no second branch to keep in step.
                ViewEvent::Action { id: Act::ComposeUp, .. } => self.compose(view, &["up", "-d"], cx)?,
                ViewEvent::Action { id: Act::ComposeDown, .. } => self.compose(view, &["down"], cx)?,
                ViewEvent::Action { id: Act::ComposeLogs, .. } =>
                    self.compose(view, &["logs", "-f", "--tail", "200"], cx)?,
                ViewEvent::Action { id: Act::Retry, .. } => { self.backoff.reset(); self.connect(cx); }
                _ => {}
            },
            // ---- the world under us changed ---------------------------------
            Event::Host(HostEvent::Config) => self.reconfigure(cx)?,
            _ => {}
        }
        Ok(())                              // an `Ok` marks the model dirty by itself
    }

    fn render(&self, view: &View, ui: &mut Ui) {
        // Three windows, one table, three selections: the host keeps them apart.
        let picked = view.selection(Part::Boxes);

        ui.table(Part::Boxes)
            .columns([col("name", m!(col_name)), col("state", m!(col_state)).chip(),
                      col("image", m!(col_image)), col("status", m!(col_status))])
            .sort("name", Asc).search().select(Select::Multi)
            .notify(Notify::SELECTION)   // asked for only because `stats` needs it
            .facet("state", m!(f_state), states())
            .actions([act(Act::Start, m!(a_start)).at(ROW),
                      act(Act::Stop, m!(a_stop)).confirm(m!(q_stop)).at(ROW),
                      act(Act::Restart, m!(a_restart)).at(ROW),
                      act(Act::Remove, m!(a_remove)).danger().confirm(m!(q_remove)).at(ROW),
                      act(Act::Shell, m!(a_shell)).key("enter").at(ROW),
                      act(Act::Logs, m!(a_logs)).key("l").at(ROW)])
            .empty(m!(no_containers))
            .rows(self.boxes.iter().map(|(id, c)| row(id)
                .cells([text(d!(&c.name)), text(c.state.label()).tone(c.state.tone()),
                        text(d!(&c.image)), text(d!(&c.status))])
                .facet("state", c.state.as_str())));

        // One tab per container. No line of output is named in this snapshot —
        // `ui.log` takes a channel and nothing else.
        if self.logs.is_empty() {
            ui.text(Part::Logs).lines([line().dim(m!(no_logs))]);   // the hatch, for one line of nothing
        } else {
            let tabs = self.logs.iter().map(|(id, l)| {
                let part = Part::Log(id.clone());
                ui.log(part.clone()).channel(l.channel).follow().search().wrap()
                    .actions([act(Act::FromStart, m!(a_from_start)).on(l.from_start),
                              act(Act::CloseLog, m!(a_close_log))]);
                tab(part, d!(self.name_of(id)))
            }).collect::<Vec<_>>();
            ui.tabs(Part::Logs, tabs);
        }

        // Only what this window picked: three windows, three charts, one engine.
        // The five-minute window is declared once, at the series.
        ui.chart(Part::Metrics).line().title(m!(chart_title))
            .series(picked.iter().filter_map(|id| self.metrics.get(id))
                .flat_map(|(cpu, mem)| [cpu.id(), mem.id()]));

        let file = view.context().project_root()
            .and_then(|r| self.compose.get(r)).and_then(Option::as_ref);
        ui.detail(Part::Compose)
            .title(match file { Some(p) => d!(p.display()), None => m!(no_compose).into() })
            .actions([act(Act::ComposeUp, m!(a_up)).enabled(file.is_some()),
                      act(Act::ComposeDown, m!(a_down)).danger().confirm(m!(q_down)),
                      act(Act::ComposeLogs, m!(a_compose_logs)).enabled(file.is_some())])
            .body(self.compose_log.map(|_| Part::ComposeLog));
        if let Some(ch) = self.compose_log { ui.log(Part::ComposeLog).channel(ch).follow().search(); }

        ui.tabs(Part::Root, [tab(Part::Boxes, m!(t_boxes)), tab(Part::Logs, m!(t_logs)),
                             tab(Part::Metrics, m!(t_metrics)), tab(Part::Compose, m!(t_compose))]);
        ui.root(Part::Root);

        let running = self.boxes.values().filter(|c| c.state == State::Running).count();
        ui.status([status::item("docker").icon(icon::BOX)
            .text(m!(status_count, running = running, total = self.boxes.len()))
            .tone(if self.trouble.is_some() { Tone::Danger } else { Tone::Normal })]);

        // A banner button is an action record like any other: it has a label,
        // a catalogue key and one place where both are declared.
        if let Some(err) = &self.trouble {
            ui.notice(Notice::Engine, Tone::Error, m!(engine_down))
                .body(d!(err))
                .action(act(Act::Retry, m!(a_retry)));
        }
    }
}

// ---------------------------------------------------------------- machinery

impl Docker {
    /// Every invocation carries the transport in one place. Six call sites with
    /// their own idea of `DOCKER_HOST` is how a panel ends up showing two engines.
    fn docker(&self, args: &[&str]) -> Command {
        let mut c = cmd("docker");
        if !self.cfg.context.is_empty() { c = c.args(["--context", &self.cfg.context]); }
        c = c.args(args);
        if self.cfg.host.is_empty() { c } else { c.env("DOCKER_HOST", &self.cfg.host) }
    }

    /// A tagged stream that outlived the last generation comes back by tag. Only
    /// the log tabs need their handle here; the rest `connect` finds for itself.
    fn reclaim(&mut self, tag: Res, cx: &mut Cx<Self>) {
        let Res::Log(id) = &tag else { return };
        let Some(p) = cx.process().by_tag(tag.clone()) else { return };
        self.logs.insert(id.clone(), Logs { channel: p.channel(), proc: p, from_start: false });
    }

    fn connect(&mut self, cx: &mut Cx<Self>) {
        let started = cx.process().spawn(self.docker(&["events", "--format", "{{json .}}"]))
            .stdout(Framing::JsonLines)      // a line is a frame; the JSON is ours
            .stderr(Sink::Journal)           // dockerd's complaints belong to the human
            .overflow(Overflow::Stall)       // a dropped event is a row that never updates
            .tag(Res::Events).on_adopt(OnAdopt::Keep)   // no protocol state: it outlives us
            .label("docker events").start();
        match started {
            // A taken tag is a find, not an error: our own previous generation or
            // a neighbouring window is already listening, and `adopted` says so.
            Ok(ev) => {
                self.events = Some(ev.proc);
                self.trouble = None;
                self.backoff.reset();
                self.refresh(cx);
            }
            Err(e) => self.trouble = Some(e.to_string()),
        }
    }

    fn engine_gone(&mut self, exit: Exit, cx: &mut Cx<Self>) {
        self.events = None;
        // Our own `SIGTERM` is not a failure: the host, not the exit code, says so.
        if matches!(exit.outcome(), Outcome::Cancelled) { return; }
        self.trouble = Some(exit.reason.clone());
        if let Some(pause) = self.backoff.next() { cx.timer().after(pause, Alarm::Redial); }
    }

    /// `/events` says what changed, never what is. The list is a separate ask.
    fn refresh(&mut self, cx: &mut Cx<Self>) {
        cx.process()
            .run(self.docker(&["ps", "-a", "--no-trunc", "--format", "{{json .}}"]))
            .timeout(ms(10_000))
            .label("docker ps")
            .then(|this, _cx, out| {
                let out = out?.check()?;
                this.boxes.clear();
                for line in out.stdout_text().lines() {
                    let p: PsLine = serde_json::from_str(line)?;
                    this.boxes.insert(
                        short(&p.id),
                        Container {
                            name: p.names.split(',').next().unwrap_or_default().to_string(),
                            image: p.image,
                            state: State::parse(&p.state),
                            status: p.status,
                        },
                    );
                }
                Ok(())
            });
    }

    fn apply(&mut self, e: EventLine, cx: &mut Cx<Self>) -> Result<()> {
        if e.kind != "container" { return Ok(()); }
        let id = short(&e.id);
        match e.status.as_str() {
            // A destroyed container takes its log file with it, so the tab would
            // show a ring nobody can extend; a stopped one keeps both.
            "destroy" => { self.boxes.remove(&id); self.close_log(&id)?; }
            // A container we have never seen needs the fields only `ps` carries.
            status => match self.boxes.get_mut(&id) {
                Some(c) => c.state = State::parse(match status {
                    "start" | "unpause" => "running", "die" | "stop" => "exited",
                    "pause" => "paused", "restart" => "restarting", other => other,
                }),
                None => self.refresh(cx),
            },
        }
        Ok(())
    }

    /// The series ring lives at the host: the window and the thinning are its
    /// problem, so nothing grows in here — and the model does not move either.
    fn sample(&mut self, frame: Frame, cx: &mut Cx<Self>) -> Result<()> {
        let s: StatsLine = serde_json::from_slice(frame.bytes())?;
        if let Some((cpu, mem)) = self.metrics.get(&short(&s.id)) {
            cpu.push(cx.now(), percent(&s.cpu_perc));
            mem.push(cx.now(), bytes_of(&s.mem_usage));
        }
        cx.clean();
        Ok(())
    }

    fn lifecycle(&self, verb: &'static str, rows: Vec<BoxId>, cx: &mut Cx<Self>) {
        for id in rows {
            cx.process().run(self.docker(&[verb, &id])).timeout(ms(30_000)).label(verb)
                .then(|this, cx, out| this.report(out, cx));
        }
    }

    fn remove(&self, rows: Vec<BoxId>, cx: &mut Cx<Self>) {
        for id in rows {
            // The idempotency key: a panic mid-removal must not remove a
            // container that was recreated under the same name.
            cx.process().run(self.docker(&["rm", "-f", &id]))
                .once(Once::Remove(id.clone())).timeout(ms(30_000)).label("docker rm")
                .then(|this, cx, out| this.report(out, cx));
        }
    }

    fn shell(&self, view: ViewId, rows: Vec<BoxId>, cx: &mut Cx<Self>) -> Result<()> {
        let Some(id) = rows.first() else { return Ok(()) };
        let s = cx.sessions().create(self.docker(&["exec", "-it", id, "sh"]))
            .tag("container", id).reuse().start()?;
        cx.view(view).reveal_session(s);      // in the window that asked
        Ok(())
    }

    /// One place where a failed short command becomes a banner. The verdict is
    /// the host's: a container we stopped ourselves is `Cancelled`, not `Failed`.
    fn report(&mut self, out: Result<Completion>, _cx: &mut Cx<Self>) -> Result<()> {
        let out = out?;
        if let Outcome::Failed(_) = out.outcome() {
            self.trouble = Some(out.stderr_text().trim().to_string());
        }
        Ok(())
    }

    /// The union over windows: one `docker stats` for three panels, because the
    /// engine is one and so is the cost of asking it.
    fn restat(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        let mut want: Vec<BoxId> = self.picked.values().flatten().cloned().collect();
        want.sort();
        want.dedup();
        if want == self.stats_for { return Ok(()); }
        // Signalling a process that is already gone is `Ok(false)`, not an error.
        if let Some(p) = self.stats.take() { p.signal(Signal::Term)?; }
        self.metrics.retain(|id, _| want.contains(id));
        let window = secs(self.cfg.window_s);
        for id in &want {
            let name = self.name_of(id);
            self.metrics.entry(id.clone()).or_insert_with(|| (
                cx.series(m!(s_cpu, name = name.clone()), Unit::Percent, window, 300),
                cx.series(m!(s_mem, name = name.clone()), Unit::Bytes, window, 300),
            ));
        }
        self.stats_for = want;
        if self.stats_for.is_empty() { return Ok(()); }   // nobody watching: no process, no cost
        let ids: Vec<&str> = self.stats_for.iter().map(String::as_str).collect();
        self.stats = Some(cx.process()
            .spawn(self.docker(&["stats", "--no-trunc", "--format", "{{json .}}"]).args(ids))
            .stdout(Framing::JsonLines).stderr(Sink::Journal)
            .overflow(Overflow::DropOldest)      // a stale sample is worse than none
            .tag(Res::Stats).on_adopt(OnAdopt::Restart)   // the id list is generation state
            .label("docker stats").start()?.proc);
        Ok(())
    }

    fn open_log(&mut self, id: &str, from_start: bool, cx: &mut Cx<Self>) -> Result<()> {
        if self.logs.contains_key(id) { return Ok(()); }
        let tail = if from_start { "all".to_string() } else { self.cfg.log_lines.to_string() };
        let p = cx.process()
            .spawn(self.docker(&["logs", "-f", "--timestamps", "--tail", &tail, id]))
            // Both streams into one channel: a human reads them interleaved, the
            // way a terminal shows them. Neither reaches this plugin.
            .output(Sink::Journal)
            .ring(self.cfg.log_lines)
            .overflow(Overflow::DropOldest)          // a log is not a protocol
            .tag(Res::Log(id.to_string())).on_adopt(OnAdopt::Keep)
            .label("docker logs").start()?.proc;
        self.logs.insert(id.into(), Logs { channel: p.channel(), proc: p, from_start });
        Ok(())
    }

    fn close_log(&mut self, id: &str) -> Result<()> {
        if let Some(l) = self.logs.remove(id) { l.proc.signal(Signal::Term)?; }
        Ok(())
    }

    /// Looked up once per project root and remembered: a window is reopened far
    /// more often than a compose file moves, and `render` must stay pure.
    fn find_compose(&mut self, root: &Path) -> Option<&PathBuf> {
        self.compose.entry(root.to_path_buf()).or_insert_with(|| compose_file(root)).as_ref()
    }

    fn compose(&mut self, view: ViewId, args: &[&str], cx: &mut Cx<Self>) -> Result<()> {
        let root = cx.views().get(view).and_then(|c| c.project_root()).map(Path::to_path_buf);
        let Some(file) = root.and_then(|r| self.find_compose(&r).cloned()) else { return Ok(()) };
        let path = file.to_string_lossy().to_string();
        let mut argv = vec!["compose", "-f", &path];
        argv.extend_from_slice(args);
        let p = cx.process().spawn(self.docker(&argv))
            .output(Sink::Journal).overflow(Overflow::DropOldest)
            .group()                                 // compose spawns children; SIGTERM must reach them
            .tag(Res::Compose).on_adopt(OnAdopt::Keep)
            .label("docker compose").start()?.proc;
        self.compose_log = Some(p.channel());
        Ok(())
    }

    fn reconfigure(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        let next: Cfg = cx.settings();
        let moved = next.host != self.cfg.host || next.context != self.cfg.context;
        self.cfg = next;
        // A different engine is a different world: every stream we hold talks to
        // the old one.
        if moved { self.teardown(cx)?; self.connect(cx); }
        Ok(())
    }

    /// The engine moved, or the last window closed. Down by tag: processes of a
    /// previous generation are ours, and we were never handed their handles.
    fn teardown(&mut self, cx: &mut Cx<Self>) -> Result<()> {
        let tags = [Res::Events, Res::Stats, Res::Compose].into_iter()
            .chain(self.logs.keys().map(|id| Res::Log(id.clone())));
        for t in tags { cx.process().signal_by_tag(t, Signal::Term)?; }
        // Everything that described the old engine goes; the windows, the
        // settings and the compose lookups stay, because none of them moved.
        let (cfg, compose, picked) = (self.cfg.clone(), take(&mut self.compose), take(&mut self.picked));
        *self = Self { cfg, compose, picked, backoff: fresh_backoff(), ..Default::default() };
        Ok(())
    }

    fn name_of(&self, id: &str) -> String {
        self.boxes.get(id).map_or_else(|| id.to_string(), |c| c.name.clone())
    }
}

// ------------------------------------------------------------------ parsing

#[derive(Deserialize)]
struct PsLine {
    #[serde(rename = "ID")] id: String,
    #[serde(rename = "Names")] names: String,
    #[serde(rename = "Image")] image: String,
    #[serde(rename = "State")] state: String,
    #[serde(rename = "Status")] status: String,
}

#[derive(Deserialize)]
struct EventLine {
    #[serde(rename = "Type", default)] kind: String,
    #[serde(rename = "id", default)] id: String,
    #[serde(rename = "status", default)] status: String,
}

#[derive(Deserialize)]
struct StatsLine {
    #[serde(rename = "ID")] id: String,
    #[serde(rename = "CPUPerc")] cpu_perc: String,
    #[serde(rename = "MemUsage")] mem_usage: String,
}

// ------------------------------------------------------------------- pieces

/// A restarting dockerd is normal; a spin against a dead socket is not.
fn fresh_backoff() -> Backoff { Backoff::exponential(ms(1_000), ms(30_000)) }

fn short(id: &str) -> String { id.chars().take(12).collect() }

/// `"0.15%"` → `0.15`.
fn percent(s: &str) -> f64 { s.trim_end_matches('%').parse().unwrap_or(0.0) }

/// `"12.3MiB / 7.68GiB"` → bytes of the first half.
fn bytes_of(s: &str) -> f64 {
    let head = s.split('/').next().unwrap_or("").trim();
    let digits = head.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let scale = match &head[digits.len()..] {
        "KiB" => 1024.0, "MiB" => 1_048_576.0, "GiB" => 1_073_741_824.0,
        "kB" => 1e3, "MB" => 1e6, "GB" => 1e9, _ => 1.0,
    };
    digits.trim().parse::<f64>().unwrap_or(0.0) * scale
}

fn states() -> [(&'static str, Message); 6] {
    [("created", m!(state_created)), ("running", m!(state_running)),
     ("paused", m!(state_paused)), ("restarting", m!(state_restarting)),
     ("exited", m!(state_exited)), ("dead", m!(state_dead))]
}

/// Readable only because the manifest asks for `dirs = ["projects"]`.
fn compose_file(root: &Path) -> Option<PathBuf> {
    ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"]
        .iter().map(|n| root.join(n)).find(|p| p.is_file())
}
