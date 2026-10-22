use std::sync::{Arc, Mutex, Weak};

pub const MIRROR_LIMIT: usize = 8 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mirrored {
    Snapshot(Vec<u8>),
    Output(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lost;

pub type Wake = Box<dyn Fn() + Send + Sync>;

pub struct Mirror {
    queue: Mutex<Queue>,
    wake: Wake,
}

struct Queue {
    items: Vec<Mirrored>,
    bytes: usize,
    lost: bool,
}

impl Mirror {
    pub(crate) fn new(snapshot: Vec<u8>, wake: Wake) -> Arc<Self> {
        let bytes = snapshot.len();
        Arc::new(Self {
            queue: Mutex::new(Queue { items: vec![Mirrored::Snapshot(snapshot)], bytes, lost: false }),
            wake,
        })
    }

    pub fn take(&self) -> Result<Vec<Mirrored>, Lost> {
        let mut queue = self.queue.lock().unwrap();
        if queue.lost {
            return Err(Lost);
        }
        queue.bytes = 0;
        Ok(std::mem::take(&mut queue.items))
    }

    fn push(&self, item: Mirrored) {
        {
            let mut queue = self.queue.lock().unwrap();
            if queue.lost {
                return;
            }
            let len = match &item {
                Mirrored::Snapshot(bytes) | Mirrored::Output(bytes) => bytes.len(),
                Mirrored::Resize { .. } => 0,
            };
            if queue.bytes + len > MIRROR_LIMIT {
                *queue = Queue { items: Vec::new(), bytes: 0, lost: true };
            } else {
                queue.bytes += len;
                match (queue.items.last_mut(), item) {
                    (Some(Mirrored::Output(last)), Mirrored::Output(bytes)) => last.extend_from_slice(&bytes),
                    (_, item) => queue.items.push(item),
                }
            }
        }
        (self.wake)();
    }
}

#[derive(Default)]
pub(crate) struct Mirrors(Mutex<Vec<Weak<Mirror>>>);

impl Mirrors {
    pub(crate) fn add(&self, mirror: &Arc<Mirror>) {
        self.0.lock().unwrap().push(Arc::downgrade(mirror));
    }

    pub(crate) fn output(&self, bytes: &[u8]) {
        self.each(|mirror| mirror.push(Mirrored::Output(bytes.to_vec())));
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) {
        self.each(|mirror| mirror.push(Mirrored::Resize { cols, rows }));
    }

    fn each(&self, push: impl Fn(&Mirror)) {
        self.0.lock().unwrap().retain(|weak| weak.upgrade().map(|mirror| push(&mirror)).is_some());
    }
}
