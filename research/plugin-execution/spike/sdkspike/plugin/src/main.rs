//! A git panel in the shape of `sdk.md`, cut down to what the three open
//! questions touch: nested `then` closures that mutate `self`, a part that
//! disappears after a commit, identifiers with arguments on the wire.
use molf::prelude::*;

#[derive(Clone, PartialEq, Debug, Act)]
enum Act { Stage, Refresh, Head, Slot(u8) }

#[derive(Clone, PartialEq, Debug, Tag)]
enum Alarm { Tick, Linger(u64) }

#[derive(Clone, PartialEq, Debug, Part)]
enum Part { Changes, Commit, Log(String) }

#[molf::plugin]
struct Git {
    files: Vec<String>,
    head: String,
    committed: bool,
    ticks: u32,
    slot: Option<u8>,
}

impl Plugin for Git {
    type Act = Act;
    type Timer = Alarm;
    type Part = Part;

    fn new(cx: &mut Cx<Self>) -> Self {
        cx.timer().after(100, Alarm::Tick);
        Self { files: vec![], head: String::new(), committed: false, ticks: 0, slot: None }
    }

    fn update(&mut self, ev: Event, cx: &mut Cx<Self>) -> Result<()> {
        match ev {
            Event::Host(HostEvent::Started) => self.refresh(cx),
            Event::View { view, event } => match event {
                ViewEvent::Opened => {
                    cx.timer().cancel(Alarm::Linger(view.0));
                    self.refresh(cx);
                }
                ViewEvent::Closed => cx.timer().after(1000, Alarm::Linger(view.0)),
                ViewEvent::Action { id: Act::Stage, rows, .. } => {
                    for r in rows {
                        // Fire and forget: the watcher would trigger the refresh.
                        cx.process().run(cmd("git").args(["add", &r])).then(|_, _, _| Ok(()));
                    }
                }
                ViewEvent::Action { id: Act::Refresh, part: Part::Log(name), .. } => {
                    cx.log(&format!("refresh log {name}"));
                    cx.clean();
                }
                ViewEvent::Action { id: Act::Refresh, .. } => self.refresh(cx),
                // (3) `call`: the answer is needed now, with a deadline.
                ViewEvent::Action { id: Act::Head, .. } => {
                    let out = cx.process().run(cmd("git").args(["rev-parse", "HEAD"])).call(200)?;
                    self.head = out.stdout_text().trim().to_owned();
                }
                ViewEvent::Action { id: Act::Slot(n), .. } => self.slot = Some(n),
                ViewEvent::Submit { part: Part::Commit, fields } => {
                    let msg = fields.get("message").to_owned();
                    if msg.is_empty() {
                        return cx.view(view).reject(Part::Commit, "message", "empty");
                    }
                    // Nested continuations: commit, then refresh from inside the closure.
                    cx.process().run(cmd("git").args(["commit", "-m", &msg])).then(move |this, cx, done| {
                        done?.check()?;
                        this.committed = true;
                        cx.log(&format!("committed {msg}"));
                        this.refresh(cx);
                        Ok(())
                    });
                }
                ViewEvent::Submit { .. } => {}
            },
            Event::Timer(Alarm::Tick) => {
                self.ticks += 1;
                cx.clean();
            }
            Event::Timer(Alarm::Linger(v)) => cx.log(&format!("linger for view {v} expired")),
        }
        Ok(())
    }

    fn render(&self, _view: ViewId, ui: &mut Ui<Self>) {
        ui.list(Part::Changes).rows(self.files.iter().map(|f| row(f).title(f)));
        if !self.committed {
            ui.form(Part::Commit).field("message");
        }
        ui.log(Part::Log("git".into()));
        ui.root(Part::Changes);
    }
}

impl Git {
    fn refresh(&mut self, cx: &mut Cx<Self>) {
        cx.process().run(cmd("git").args(["status", "--porcelain"])).then(|this, _cx, out| {
            let out: Completion = out?.check()?;
            this.files = out.stdout_text().lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect();
            Ok(())
        });
    }
}
