//! A lifecycle probe, not a replacement for the panel SDK.
//! The author-facing task is linear; operation correlation stays in the adapter.

use futures::{channel::oneshot, executor::LocalPool, task::LocalSpawnExt};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

wit_bindgen::generate!({ path: "../wit", world: "probe" });
use molf::lifecycle_probe::{host, types::*};

type Inbox = Rc<RefCell<BTreeMap<u64, oneshot::Sender<Result<String, String>>>>>;

async fn run(task: u64, delay_ms: u32, inbox: Inbox) -> Result<String, String> {
    let id = host::start(task, delay_ms)?;
    let (tx, rx) = oneshot::channel();
    inbox.borrow_mut().insert(id, tx);
    rx.await.map_err(|_| "operation lost".to_string())?
}

struct Finished {
    action: Action,
    root: String,
    result: Result<String, String>,
}
#[derive(Default)]
struct Model {
    views: BTreeMap<u64, Context>,
    cache: BTreeMap<String, String>,
    executor: LocalPool,
    completed: Rc<RefCell<Vec<Finished>>>,
    inbox: Inbox,
}

impl Model {
    fn handle(&mut self, event: Event) -> Answer {
        let mut clears = Vec::new();
        let mut finished = Vec::new();
        match event {
            Event::Context(context) => {
                self.views.insert(context.view, context);
            }
            Event::Close(id) => {
                self.views.remove(&id);
            }
            Event::Done(completion) => {
                if let Some(tx) = self.inbox.borrow_mut().remove(&completion.operation) {
                    let _ = tx.send(completion.output);
                }
            }
            Event::Start(action) => {
                let context = self.views.get(&action.view).expect("mounted view");
                assert_eq!(context.epoch, action.epoch);
                let root = context.root.clone();
                let inbox = self.inbox.clone();
                let completed = self.completed.clone();
                self.executor
                    .spawner()
                    .spawn_local(async move {
                        // Two dependent calls demonstrate that author code does not
                        // need an enum for intermediate process completion states.
                        let result = async {
                            run(action.task, action.delay_ms, inbox.clone()).await?;
                            run(action.task, 1, inbox).await
                        }
                        .await;
                        completed.borrow_mut().push(Finished {
                            action,
                            root,
                            result,
                        });
                    })
                    .expect("local task");
            }
            Event::Blocking(action) => {
                let root = self.views[&action.view].root.clone();
                let output = host::blocking(action.task, action.delay_ms).expect("fixture");
                self.cache.insert(root, output);
            }
            Event::Ping => {}
        }

        // Existing futures machinery supplies the ready queue. Production must
        // additionally bound guest execution with the host's epoch watchdog.
        self.executor.run_until_stalled();
        for done in self.completed.borrow_mut().drain(..) {
            finished.push(done.action.task);
            if let Ok(output) = done.result {
                self.cache.insert(done.root, output);
                clears.push(Clear {
                    view: done.action.view,
                    epoch: done.action.epoch,
                    field_revision: done.action.field_revision,
                });
            }
        }
        Answer {
            panels: self
                .views
                .values()
                .map(|view| Panel {
                    view: view.view,
                    epoch: view.epoch,
                    root: view.root.clone(),
                    value: self.cache.get(&view.root).cloned().unwrap_or_default(),
                })
                .collect(),
            clears,
            finished,
        }
    }
}

thread_local! { static MODEL: RefCell<Model> = RefCell::new(Model::default()); }
struct Component;
impl Guest for Component {
    fn handle(event: Event) -> Answer {
        MODEL.with_borrow_mut(|model| model.handle(event))
    }
}
export!(Component);
