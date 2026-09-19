use molf_files_spike::wire::*;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Duration,
};

struct Daemon {
    child: Child,
    output: mpsc::Receiver<Response>,
}
impl Daemon {
    fn new() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_molf-files-spike"))
            .arg("--daemon")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                if let Ok(response) = serde_json::from_str(&line)
                    && tx.send(response).is_err()
                {
                    break;
                }
            }
        });
        Self { child, output: rx }
    }
    fn send(&mut self, root: &std::path::Path, id: u64, operation: Operation) {
        let input = self.child.stdin.as_mut().unwrap();
        serde_json::to_writer(
            &mut *input,
            &Request {
                id,
                generation: 7,
                root: PathBytes::new(root),
                operation,
            },
        )
        .unwrap();
        input.write_all(b"\n").unwrap();
        input.flush().unwrap();
    }
    fn reply(&self, id: u64) -> Payload {
        loop {
            if let Response::Reply {
                id: got,
                generation,
                payload,
            } = self.output.recv_timeout(Duration::from_secs(3)).unwrap()
                && got == id
            {
                assert_eq!(generation, 7);
                return payload;
            }
        }
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
#[test]
fn native_watch_sees_atomic_save_and_survives_one_consumer_leaving() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a"), "first").unwrap();
    let mut daemon = Daemon::new();
    for owner in [10, 20] {
        daemon.send(
            dir.path(),
            owner,
            Operation::Watch {
                path: PathBytes::default(),
                owner,
            },
        );
        assert!(matches!(daemon.reply(owner), Payload::Watching));
    }
    daemon.send(dir.path(), 30, Operation::Unwatch { owner: 10 });
    // A round trip orders the unsubscribe before the mutation, without sleeping.
    daemon.send(
        dir.path(),
        31,
        Operation::Read {
            path: PathBytes::new("a"),
        },
    );
    assert!(matches!(daemon.reply(31), Payload::Document(_)));
    while daemon.output.try_recv().is_ok() {}
    std::fs::write(dir.path().join("tmp"), "second").unwrap();
    std::fs::rename(dir.path().join("tmp"), dir.path().join("a")).unwrap();
    loop {
        if let Response::Invalidated { owners, .. } =
            daemon.output.recv_timeout(Duration::from_secs(3)).unwrap()
        {
            assert_eq!(owners, vec![20]);
            break;
        }
    }
    daemon.send(
        dir.path(),
        32,
        Operation::Read {
            path: PathBytes::new("a"),
        },
    );
    match daemon.reply(32) {
        Payload::Document(doc) => assert_eq!(doc.text, "second"),
        other => panic!("{other:?}"),
    }
}
