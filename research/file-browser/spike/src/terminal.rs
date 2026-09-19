//! A control terminal in the same daemon: IO and encoding never run in GPUI.
use molf_files_spike::{watch, wire::*};
use molf_session::{Launch, Scroll, Session, SessionId};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
const FRAME_INTERVAL: Duration = Duration::from_millis(16);
fn rgb(c: molf_session::Rgb) -> u32 {
    u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b)
}
pub fn start(output: Arc<Mutex<std::io::Stdout>>) -> mpsc::Sender<Request> {
    let (send, receive) = mpsc::channel::<Request>();
    let (signal, changes) = mpsc::sync_channel(1);
    let session: Arc<Mutex<Option<Arc<Session>>>> = Arc::new(Mutex::new(None));
    let display = session.clone();
    std::thread::spawn(move || {
        while changes.recv().is_ok() {
            std::thread::sleep(FRAME_INTERVAL);
            while changes.try_recv().is_ok() {}
            let Some(session) = display.lock().unwrap().clone() else {
                continue;
            };
            let frame = session.frame();
            let rows = frame
                .rows
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|span| (span.text, span.fg.map(rgb), span.bg.map(rgb)))
                        .collect()
                })
                .collect();
            watch::emit(
                &output,
                &Response::TerminalFrame {
                    rows,
                    fg: rgb(frame.fg),
                    bg: rgb(frame.bg),
                    cursor: frame.cursor,
                },
            );
        }
    });
    std::thread::spawn(move || {
        for request in receive {
            match request.operation {
                Operation::TerminalStart => {
                    if session.lock().unwrap().is_some() {
                        continue;
                    }
                    let cwd = match std::fs::canonicalize(request.root.path()) {
                        Ok(path) => path,
                        Err(e) => {
                            eprintln!("terminal cwd: {e}");
                            continue;
                        }
                    };
                    let wake = signal.clone();
                    let mut launch = Launch::shell(cwd);
                    if std::env::var_os("MOLF_TEST_SHELL").is_some() {
                        launch.program = "/bin/sh".into();
                        launch.args = vec!["-i".into()];
                        launch.env.push(("PS1".into(), "$ ".into()));
                    }
                    match Session::spawn(
                        SessionId(1),
                        launch,
                        Arc::new(move |_, _| {
                            let _ = wake.try_send(());
                        }),
                    ) {
                        Ok(created) => {
                            *session.lock().unwrap() = Some(Arc::new(created));
                            let _ = signal.try_send(());
                        }
                        Err(e) => eprintln!("terminal spawn: {e}"),
                    }
                }
                operation => {
                    let Some(session) = session.lock().unwrap().clone() else {
                        continue;
                    };
                    match operation {
                        Operation::TerminalKey {
                            key,
                            text,
                            modifiers,
                            action,
                        } => session.key(crate::keys::physical(&key), modifiers, &text, action),
                        Operation::TerminalResize { cols, rows } => {
                            session.resize(cols, rows);
                            let _ = signal.try_send(());
                        }
                        Operation::TerminalScroll { rows } => {
                            session.scroll(Scroll::By(rows));
                            let _ = signal.try_send(());
                        }
                        _ => {}
                    }
                }
            }
        }
    });
    send
}
