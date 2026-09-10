//! A deliberately small host: component calls never wait for child processes.
use anyhow::{Context as _, Result, bail, ensure};
use molf_proto::{SessionInfo, plugin::*};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use wasmtime::{
    Config, Engine, Store, StoreLimits, StoreLimitsBuilder,
    component::{Component, Linker, ResourceTable},
};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

mod process;
wasmtime::component::bindgen!({ path: "../../../wit", world: "plugin" });
use molf::plugin_lab::{host, types::*};

pub trait Sessions: Send + Sync {
    fn exists(&self, id: u64) -> bool;
    fn open_log(&self, root: &str, path: &Path) -> Result<SessionInfo>;
}
#[derive(Clone)]
struct Scope {
    context: Context,
    generation: u64,
}
struct JobRecord {
    id: u64,
    plugin: String,
    scope: Scope,
    label: String,
    cancel: Arc<AtomicBool>,
    state: String,
    tail: String,
    completion: Option<Completion>,
    delivered: bool,
    log: PathBuf,
    session: Option<SessionInfo>,
    mutating: bool,
}
type Jobs = Arc<Mutex<BTreeMap<u64, JobRecord>>>;
struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
    plugin: String,
    scope: Option<Scope>,
    jobs: Jobs,
    next_job: Arc<std::sync::atomic::AtomicU64>,
    log_dir: PathBuf,
    sessions: Arc<dyn Sessions>,
    clears: Vec<(Context, u64)>,
    reveal: Option<SessionInfo>,
}
impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}
impl molf::plugin_lab::types::Host for State {}
impl host::Host for State {
    fn start(&mut self, command: Command) -> Result<u64, String> {
        let scope = self.scope.clone().ok_or("render cannot start operations")?;
        let allowed = match self.plugin.as_str() {
            "git" => command.program == "git",
            "runbook" => command.program == "sh",
            _ => false,
        };
        if !allowed {
            return Err("Program is outside the fixture grant".into());
        }
        if command.args.len() > 128 || command.args.iter().map(String::len).sum::<usize>() > 65_536
        {
            return Err("Command is too large".into());
        }
        let mut jobs = self.jobs.lock().unwrap();
        if jobs
            .values()
            .filter(|j| j.plugin == self.plugin && j.state == "running")
            .count()
            >= 4
        {
            return Err("Four processes are already running".into());
        }
        let mutating =
            command.program == "git" && command.args.first().is_none_or(|s| s != "status");
        if mutating
            && jobs.values().any(|j| {
                j.mutating && j.scope.context.root == scope.context.root && j.state == "running"
            })
        {
            return Err("A Git mutation is already running in this worktree".into());
        }
        if jobs.len() >= 64 {
            if let Some(id) = jobs
                .iter()
                .find(|(_, j)| j.delivered && j.state != "running")
                .map(|(id, _)| *id)
            {
                if let Some(old) = jobs.remove(&id) {
                    let _ = std::fs::remove_file(old.log);
                }
            } else {
                return Err("Operation history is full".into());
            }
        }
        let id = self.next_job.fetch_add(1, Ordering::Relaxed);
        let log = self.log_dir.join(format!("job-{id}.log"));
        let cancel = Arc::new(AtomicBool::new(false));
        jobs.insert(
            id,
            JobRecord {
                id,
                plugin: self.plugin.clone(),
                scope: scope.clone(),
                label: command.label.clone(),
                cancel: cancel.clone(),
                state: "running".into(),
                tail: String::new(),
                completion: None,
                delivered: false,
                log: log.clone(),
                session: None,
                mutating,
            },
        );
        let jobs = self.jobs.clone();
        std::thread::spawn(move || {
            process::run(id, command, scope.context.root, log, cancel, jobs)
        });
        Ok(id)
    }
    fn clear_input(&mut self, revision: u64) {
        if let Some(scope) = &self.scope {
            self.clears.push((scope.context.clone(), revision));
        }
    }
    fn reveal_job(&mut self, id: u64) -> Result<(), String> {
        let scope = self
            .scope
            .as_ref()
            .ok_or("render cannot reveal a session")?;
        let (root, log, session) = {
            let jobs = self.jobs.lock().unwrap();
            let j = jobs.get(&id).ok_or("Job no longer retained")?;
            if j.plugin != self.plugin || j.scope.context.root != scope.context.root {
                return Err("Job belongs to a different context".into());
            }
            (
                j.scope.context.root.clone(),
                j.log.clone(),
                j.session.clone(),
            )
        };
        let info = match session {
            Some(s) if self.sessions.exists(s.id.0) => s,
            _ => self
                .sessions
                .open_log(&root, &log)
                .map_err(|e| e.to_string())?,
        };
        if let Some(job) = self.jobs.lock().unwrap().get_mut(&id) {
            job.session = Some(info.clone());
        }
        self.reveal = Some(info);
        Ok(())
    }
}
struct Runtime {
    store: Store<State>,
    guest: Plugin,
    component: Component,
    generation: u64,
    error: Option<String>,
}
struct View {
    owner: u64,
    plugin: String,
    context: Context,
    nonce: u64,
    clear: Option<FieldClear>,
}
pub struct Lab {
    engine: Engine,
    plugins: BTreeMap<String, Runtime>,
    views: BTreeMap<u64, View>,
    jobs: Jobs,
    next_view: u64,
    next_job: Arc<std::sync::atomic::AtomicU64>,
    sessions: Arc<dyn Sessions>,
    log_dir: PathBuf,
}

impl Lab {
    pub fn load(directory: &Path, logs: &Path, sessions: Arc<dyn Sessions>) -> Result<Self> {
        let mut config = Config::new();
        config.consume_fuel(true).parallel_compilation(false);
        let engine = Engine::new(&config)?;
        std::fs::create_dir_all(logs)?;
        let mut lab = Self {
            engine,
            plugins: BTreeMap::new(),
            views: BTreeMap::new(),
            jobs: Default::default(),
            next_view: 1,
            next_job: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            sessions,
            log_dir: logs.into(),
        };
        for name in ["git", "runbook"] {
            let component =
                Component::from_file(&lab.engine, directory.join(format!("{name}.wasm")))
                    .map_err(|e| anyhow::anyhow!("load {name}: {e:#}"))?;
            let runtime = lab.instantiate(name, component, 1)?;
            lab.plugins.insert(name.into(), runtime);
        }
        Ok(lab)
    }
    fn instantiate(&self, name: &str, component: Component, generation: u64) -> Result<Runtime> {
        let state = State {
            wasi: WasiCtxBuilder::new().build(),
            table: ResourceTable::new(),
            limits: StoreLimitsBuilder::new()
                .memory_size(64 << 20)
                .instances(4)
                .build(),
            plugin: name.into(),
            scope: None,
            jobs: self.jobs.clone(),
            next_job: self.next_job.clone(),
            log_dir: self.log_dir.clone(),
            sessions: self.sessions.clone(),
            clears: vec![],
            reveal: None,
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| &mut s.limits);
        store.set_fuel(20_000_000)?;
        let mut linker = Linker::new(&self.engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
        Plugin::add_to_linker::<_, wasmtime::component::HasSelf<State>>(&mut linker, |s| s)?;
        let guest = Plugin::instantiate(&mut store, &component, &linker)?;
        Ok(Runtime {
            store,
            guest,
            component,
            generation,
            error: None,
        })
    }
    fn dispatch(&mut self, plugin: &str, action: Action) -> Result<()> {
        let runtime = self.plugins.get_mut(plugin).context("missing plugin")?;
        ensure!(runtime.error.is_none(), "Plugin stopped; reload explicitly");
        runtime.store.data_mut().scope = Some(Scope {
            context: action.context.clone(),
            generation: runtime.generation,
        });
        runtime.store.set_fuel(20_000_000)?;
        if let Err(e) = runtime.guest.call_dispatch(&mut runtime.store, &action) {
            runtime.error = Some(format!("Plugin trapped: {e:#}"));
        }
        runtime.store.data_mut().scope = None;
        Ok(())
    }
    pub fn pump(&mut self) {
        let finished: Vec<_> = {
            let mut jobs = self.jobs.lock().unwrap();
            jobs.values_mut()
                .filter_map(|j| {
                    j.completion.take().map(|done| {
                        j.delivered = true;
                        (j.plugin.clone(), j.scope.clone(), done)
                    })
                })
                .collect()
        };
        for (plugin, scope, done) in finished {
            let Some(runtime) = self.plugins.get_mut(&plugin) else {
                continue;
            };
            if runtime.generation != scope.generation || runtime.error.is_some() {
                continue;
            }
            runtime.store.data_mut().scope = Some(scope);
            let _ = runtime.store.set_fuel(20_000_000);
            if let Err(e) = runtime.guest.call_completed(&mut runtime.store, &done) {
                runtime.error = Some(format!("Plugin trapped: {e:#}"));
            }
            runtime.store.data_mut().scope = None;
        }
        for runtime in self.plugins.values_mut() {
            for (context, revision) in runtime.store.data_mut().clears.drain(..) {
                if let Some(view) = self.views.get_mut(&context.view) {
                    if view.context.epoch == context.epoch && view.context.root == context.root {
                        view.clear = Some(FieldClear {
                            epoch: context.epoch,
                            revision,
                        });
                    }
                }
            }
        }
    }
    pub fn request(&mut self, owner: u64, request: PluginRequest) -> Result<PluginSnapshot> {
        self.pump();
        let id = if let PluginRequest::Open { plugin, root } = request {
            ensure!(self.plugins.contains_key(&plugin), "Unknown plugin");
            ensure!(self.views.len() < 64, "Too many views");
            let root = canonical(&root)?;
            let id = self.next_view;
            self.next_view += 1;
            let context = Context {
                view: id,
                epoch: 1,
                root,
            };
            self.views.insert(
                id,
                View {
                    owner,
                    plugin: plugin.clone(),
                    context: context.clone(),
                    nonce: 0,
                    clear: None,
                },
            );
            self.dispatch(
                &plugin,
                Action {
                    context,
                    name: "refresh".into(),
                    value: String::new(),
                    revision: 0,
                },
            )?;
            id
        } else {
            let id = match &request {
                PluginRequest::Context { view, .. }
                | PluginRequest::Poll { view }
                | PluginRequest::Action { view, .. }
                | PluginRequest::Close { view }
                | PluginRequest::Reload { view } => *view,
                _ => unreachable!(),
            };
            let view = self.views.get(&id).context("View is closed")?;
            ensure!(view.owner == owner, "View belongs to another connection");
            let plugin = view.plugin.clone();
            let context = view.context.clone();
            match request {
                PluginRequest::Context { epoch, root, .. } => {
                    ensure!(
                        epoch == context.epoch + 1,
                        "Context revision must advance by one"
                    );
                    let root = canonical(&root)?;
                    let context = Context {
                        view: id,
                        epoch,
                        root,
                    };
                    let view = self.views.get_mut(&id).unwrap();
                    view.context = context.clone();
                    view.clear = None;
                    self.dispatch(
                        &plugin,
                        Action {
                            context,
                            name: "refresh".into(),
                            value: String::new(),
                            revision: 0,
                        },
                    )?;
                }
                PluginRequest::Action {
                    epoch,
                    nonce,
                    action,
                    value,
                    revision,
                    ..
                } => {
                    ensure!(epoch == context.epoch, "Stale action context");
                    ensure!(action.len() + value.len() <= 65_536, "Action is too large");
                    if nonce > view.nonce {
                        self.views.get_mut(&id).unwrap().nonce = nonce;
                        if let Some(job) = action.strip_prefix("cancel:") {
                            let jobs = self.jobs.lock().unwrap();
                            let j = jobs.get(&job.parse()?).context("Job no longer retained")?;
                            ensure!(
                                j.plugin == plugin && j.scope.context.root == context.root,
                                "Job belongs to another context"
                            );
                            j.cancel.store(true, Ordering::Release);
                        } else {
                            self.dispatch(
                                &plugin,
                                Action {
                                    context,
                                    name: action,
                                    value,
                                    revision,
                                },
                            )?;
                        }
                    }
                }
                PluginRequest::Close { .. } => {
                    self.views.remove(&id);
                    return Ok(PluginSnapshot::default());
                }
                PluginRequest::Reload { .. } => {
                    let old = &self.plugins[&plugin];
                    let new =
                        self.instantiate(&plugin, old.component.clone(), old.generation + 1)?;
                    self.plugins.insert(plugin.clone(), new);
                    self.dispatch(
                        &plugin,
                        Action {
                            context,
                            name: "refresh".into(),
                            value: String::new(),
                            revision: 0,
                        },
                    )?;
                }
                _ => {}
            }
            id
        };
        self.pump();
        self.snapshot(id)
    }
    fn snapshot(&mut self, id: u64) -> Result<PluginSnapshot> {
        let view = self.views.get(&id).context("View is closed")?;
        let jobs: Vec<_> = self
            .jobs
            .lock()
            .unwrap()
            .values()
            .filter(|j| j.plugin == view.plugin && j.scope.context.root == view.context.root)
            .map(|j| Job {
                id: j.id,
                label: j.label.clone(),
                state: j.state.clone(),
                tail: j.tail.clone(),
                session: j.session.as_ref().map(|s| s.id.0),
            })
            .collect();
        let runtime = self.plugins.get_mut(&view.plugin).unwrap();
        let mut snapshot = PluginSnapshot {
            view: id,
            epoch: view.context.epoch,
            root: view.context.root.clone(),
            generation: runtime.generation,
            clear: view.clear.clone(),
            reveal: runtime.store.data_mut().reveal.take(),
            error: runtime.error.clone(),
            ..Default::default()
        };
        if snapshot.error.is_none() {
            runtime.store.set_fuel(20_000_000)?;
            match runtime
                .guest
                .call_render(&mut runtime.store, &view.context, &jobs)
            {
                Ok(panel) => {
                    snapshot.title = panel.title;
                    snapshot.subtitle = panel.subtitle;
                    snapshot.input = panel.input;
                    snapshot.buttons = panel.buttons.into_iter().map(convert_button).collect();
                    snapshot.rows = panel
                        .rows
                        .into_iter()
                        .map(|r| PluginRow {
                            text: r.text,
                            detail: r.detail,
                            buttons: r.buttons.into_iter().map(convert_button).collect(),
                        })
                        .collect();
                }
                Err(e) => {
                    let error = format!("Plugin trapped: {e:#}");
                    runtime.error = Some(error.clone());
                    snapshot.error = Some(error);
                }
            }
        }
        Ok(snapshot)
    }
    pub fn close_owner(&mut self, owner: u64) {
        self.views.retain(|_, v| v.owner != owner);
    }
    pub fn active_jobs(&self) -> usize {
        self.jobs
            .lock()
            .unwrap()
            .values()
            .filter(|j| j.state == "running")
            .count()
    }
}
fn canonical(root: &str) -> Result<String> {
    let path = Path::new(root).canonicalize()?;
    if !path.is_dir() {
        bail!("Context is not a directory");
    }
    Ok(path.to_str().context("Context path is not UTF-8")?.into())
}
fn convert_button(b: Button) -> PluginButton {
    PluginButton {
        action: b.action,
        label: b.label,
        enabled: b.enabled,
    }
}
