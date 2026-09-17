//! Skeleton of the author SDK: only what the three open questions need.
//!
//! 1. `then` closures stored in `Cx` across `wait` and called with
//!    `&mut Plugin` from the loop (the `'static` question).
//! 2. Parts the next `render` does not declare are dropped by the SDK diff.
//! 3. `Act`/`Tag`/`Part` are enums derived from the contract string, so the
//!    loop decodes host strings into the author's types and `Event<P>` is
//!    typed by the plugin.
wit_bindgen::generate!({ path: "../wit", world: "plugin" });

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::marker::PhantomData;

use crate::molf::sdkspike::core as host;
pub use molf_macros::{Act, Part, Tag, plugin};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Failed(String),
    TimedOut,
    Interrupted,
}

// ---------------------------------------------------------------- identifiers

/// Wire form of an identifier: what the derives implement.
pub trait Ident: Sized + Clone + PartialEq + std::fmt::Debug + 'static {
    fn encode(&self) -> String;
    fn decode(s: &str) -> Option<Self>;
}
/// Marker traits live in a module so that the author's own `enum Act`
/// does not collide with them: the prelude exports the derives, not these.
pub mod marker {
    use super::Ident;
    pub trait Act: Ident {}
    pub trait Tag: Ident {}
    pub trait Part: Ident {}
}

pub mod prelude {
    pub use crate::{Act, Tag, Part, plugin, Cx, Event, HostEvent, ViewEvent, ViewId, Ui, Plugin, Result, Completion, cmd, row};
}

/// A variant argument: anything that survives a round trip through a string.
pub trait Arg: Sized {
    fn to_arg(&self) -> String;
    fn from_arg(s: &str) -> Option<Self>;
}
impl Arg for String {
    fn to_arg(&self) -> String { self.clone() }
    fn from_arg(s: &str) -> Option<Self> { Some(s.to_owned()) }
}
macro_rules! num_arg {
    ($($t:ty),*) => {$( impl Arg for $t {
        fn to_arg(&self) -> String { self.to_string() }
        fn from_arg(s: &str) -> Option<Self> { s.parse().ok() }
    } )*};
}
num_arg!(u8, u32, u64, i32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct ViewId(pub u64);

// --------------------------------------------------------------------- events

pub enum Event<P: Plugin> {
    Host(HostEvent),
    View { view: ViewId, event: ViewEvent<P> },
    Timer(P::Timer),
}

pub enum HostEvent {
    Started,
}

pub enum ViewEvent<P: Plugin> {
    Opened,
    Closed,
    Action { part: P::Part, id: P::Act, rows: Vec<String> },
    Submit { part: P::Part, fields: Fields },
}

pub struct Fields(Vec<(String, String)>);
impl Fields {
    pub fn get(&self, name: &str) -> &str {
        self.0.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).unwrap_or("")
    }
}

pub struct Completion {
    pub ok: bool,
    pub stdout: String,
}
impl Completion {
    pub fn check(self) -> Result<Self> {
        if self.ok { Ok(self) } else { Err(Error::Failed(self.stdout)) }
    }
    pub fn stdout_text(&self) -> &str { &self.stdout }
}

// --------------------------------------------------------------------- plugin

pub trait Plugin: Sized + 'static {
    type Act: marker::Act;
    type Timer: marker::Tag;
    type Part: marker::Part;
    fn new(cx: &mut Cx<Self>) -> Self;
    fn update(&mut self, ev: Event<Self>, cx: &mut Cx<Self>) -> Result<()>;
    fn render(&self, view: ViewId, ui: &mut Ui<Self>);
}

// ------------------------------------------------------------------------- cx

type Then<P> = Box<dyn FnOnce(&mut P, &mut Cx<P>, Result<Completion>) -> Result<()>>;

pub struct Cx<P: Plugin> {
    pending: HashMap<u64, Then<P>>,
    dirty: bool,
    views: BTreeSet<ViewId>,
    published: HashMap<ViewId, BTreeSet<String>>,
    _p: PhantomData<P>,
}

impl<P: Plugin> Cx<P> {
    fn new() -> Self {
        Self { pending: HashMap::new(), dirty: false, views: BTreeSet::new(), published: HashMap::new(), _p: PhantomData }
    }
    pub fn process(&mut self) -> Process<'_, P> { Process { cx: self } }
    pub fn timer(&mut self) -> Timer<'_, P> { Timer { cx: self } }
    pub fn view(&mut self, view: ViewId) -> ViewCx<'_, P> { ViewCx { cx: self, view } }
    pub fn views(&self) -> impl Iterator<Item = ViewId> + '_ { self.views.iter().copied() }
    /// This branch changed nothing visible: skip the snapshot.
    pub fn clean(&mut self) { self.dirty = false; }
    pub fn log(&self, msg: &str) { host::log(msg); }
}

pub struct Cmd {
    program: String,
    args: Vec<String>,
}
pub fn cmd(program: &str) -> Cmd { Cmd { program: program.to_owned(), args: vec![] } }
impl Cmd {
    pub fn args<I: IntoIterator<Item = S>, S: AsRef<str>>(mut self, a: I) -> Self {
        self.args.extend(a.into_iter().map(|s| s.as_ref().to_owned()));
        self
    }
}

pub struct Process<'a, P: Plugin> { cx: &'a mut Cx<P> }
impl<'a, P: Plugin> Process<'a, P> {
    pub fn run(self, cmd: Cmd) -> Run<'a, P> { Run { cx: self.cx, cmd } }
}

/// One builder, two ends here (`wait` lives in `job`, out of scope).
pub struct Run<'a, P: Plugin> { cx: &'a mut Cx<P>, cmd: Cmd }
impl<'a, P: Plugin> Run<'a, P> {
    fn send(&self) -> u64 { host::run(&self.cmd.program, &self.cmd.args) }
    /// The reply comes back into the loop; the closure gets `&mut P`.
    pub fn then(self, f: impl FnOnce(&mut P, &mut Cx<P>, Result<Completion>) -> Result<()> + 'static) {
        let seq = self.send();
        self.cx.pending.insert(seq, Box::new(f));
    }
    /// The reply is needed now; the deadline is an argument, not a default.
    pub fn call(self, deadline_ms: u32) -> Result<Completion> {
        let seq = self.send();
        match host::wait_for(seq, deadline_ms) {
            Some(r) => Ok(Completion { ok: r.ok, stdout: r.payload }),
            None => Err(Error::TimedOut),
        }
    }
}

pub struct Timer<'a, P: Plugin> { cx: &'a mut Cx<P> }
impl<P: Plugin> Timer<'_, P> {
    pub fn after(&mut self, ms: u32, tag: P::Timer) { host::timer_after(ms, &tag.encode()); }
    pub fn cancel(&mut self, tag: P::Timer) { host::timer_cancel(&tag.encode()); }
}

pub struct ViewCx<'a, P: Plugin> { cx: &'a mut Cx<P>, view: ViewId }
impl<P: Plugin> ViewCx<'_, P> {
    pub fn reject(&mut self, part: P::Part, field: &str, msg: &str) -> Result<()> {
        host::reject(self.view.0, &part.encode(), field, msg);
        self.cx.dirty = false;
        Ok(())
    }
    pub fn dirty(&mut self) { self.cx.dirty = true; }
}

// ------------------------------------------------------------------------- ui

/// Parts declared by one `render`. Bodies are strings here: the archetype
/// dictionary is not what this spike checks.
pub struct Ui<P: Plugin> {
    parts: BTreeMap<String, String>,
    root: Option<String>,
    _p: PhantomData<P>,
}
impl<P: Plugin> Ui<P> {
    fn new() -> Self { Self { parts: BTreeMap::new(), root: None, _p: PhantomData } }
    pub fn list(&mut self, part: P::Part) -> ListB<'_> {
        ListB { body: self.parts.entry(part.encode()).or_default() }
    }
    pub fn form(&mut self, part: P::Part) -> FormB<'_> {
        FormB { body: self.parts.entry(part.encode()).or_default() }
    }
    pub fn log(&mut self, part: P::Part) { self.parts.insert(part.encode(), "log".into()); }
    pub fn root(&mut self, part: P::Part) { self.root = Some(part.encode()); }
}

pub struct Row { key: String, title: String }
pub fn row(key: &str) -> Row { Row { key: key.to_owned(), title: String::new() } }
impl Row {
    pub fn title(mut self, t: &str) -> Self { self.title = t.to_owned(); self }
}
pub struct ListB<'a> { body: &'a mut String }
impl ListB<'_> {
    pub fn rows(self, rows: impl IntoIterator<Item = Row>) -> Self {
        let mut s = String::from("list");
        for r in rows { s.push(' '); s.push_str(&r.key); s.push('='); s.push_str(&r.title); }
        *self.body = s;
        self
    }
}
pub struct FormB<'a> { body: &'a mut String }
impl FormB<'_> {
    pub fn field(self, name: &str) -> Self {
        if self.body.is_empty() { self.body.push_str("form"); }
        self.body.push(' ');
        self.body.push_str(name);
        self
    }
}

// ----------------------------------------------------------------------- loop

pub fn run<P: Plugin>() {
    use host::Letter;
    let mut cx = Cx::<P>::new();
    let mut plugin = P::new(&mut cx);
    loop {
        let letter = host::wait();
        // Dirty by default: a branch that changed nothing says `cx.clean()`.
        cx.dirty = true;
        let r = match letter {
            Letter::Started => plugin.update(Event::Host(HostEvent::Started), &mut cx),
            Letter::ViewOpened(v) => {
                cx.views.insert(ViewId(v));
                plugin.update(Event::View { view: ViewId(v), event: ViewEvent::Opened }, &mut cx)
            }
            Letter::ViewClosed(v) => {
                cx.views.remove(&ViewId(v));
                cx.published.remove(&ViewId(v));
                plugin.update(Event::View { view: ViewId(v), event: ViewEvent::Closed }, &mut cx)
            }
            Letter::Action(a) => match (P::Part::decode(&a.part), P::Act::decode(&a.id)) {
                (Some(part), Some(id)) => plugin.update(
                    Event::View { view: ViewId(a.view), event: ViewEvent::Action { part, id, rows: a.rows } },
                    &mut cx,
                ),
                _ => {
                    host::log(&format!("debug: unknown action {}/{}", a.part, a.id));
                    cx.dirty = false;
                    Ok(())
                }
            },
            Letter::Submit(s) => match P::Part::decode(&s.part) {
                Some(part) => plugin.update(
                    Event::View { view: ViewId(s.view), event: ViewEvent::Submit { part, fields: Fields(s.fields) } },
                    &mut cx,
                ),
                None => { cx.dirty = false; Ok(()) }
            },
            Letter::Timer(t) => match P::Timer::decode(&t) {
                Some(tag) => plugin.update(Event::Timer(tag), &mut cx),
                None => { host::log(&format!("debug: unknown timer {t}")); cx.dirty = false; Ok(()) }
            },
            Letter::Reply(r) => match cx.pending.remove(&r.seq) {
                Some(f) => f(&mut plugin, &mut cx, Ok(Completion { ok: r.ok, stdout: r.payload })),
                None => { cx.dirty = false; Ok(()) } // cancelled or late: nobody waits
            },
            Letter::RenderRequested((v, seq)) => {
                cx.dirty = false;
                render_view(&plugin, &mut cx, ViewId(v), seq);
                Ok(())
            }
            Letter::Shutdown => return,
        };
        if let Err(e) = r {
            host::log(&format!("error: update failed: {e:?}"));
        }
        if cx.dirty {
            host::dirty();
            cx.dirty = false;
        }
    }
}

/// `render` is a full redeclaration: what it did not declare this time is
/// dropped here, not by the author.
fn render_view<P: Plugin>(plugin: &P, cx: &mut Cx<P>, view: ViewId, seq: u64) {
    let mut ui = Ui::<P>::new();
    plugin.render(view, &mut ui);
    host::begin(view.0, seq);
    for (id, body) in &ui.parts {
        host::publish(view.0, id, body);
    }
    let prev = cx.published.entry(view).or_default();
    for old in prev.iter() {
        if !ui.parts.contains_key(old) {
            host::drop_part(view.0, old);
        }
    }
    *prev = ui.parts.keys().cloned().collect();
    if let Some(root) = &ui.root {
        host::set_root(view.0, root);
    }
    host::commit(view.0, seq);
}
