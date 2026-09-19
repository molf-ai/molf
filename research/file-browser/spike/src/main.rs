use molf_files_spike::{fs, watch, wire::*};
use std::{
    io::BufRead,
    sync::{Arc, Mutex},
};
#[cfg(feature = "gui")]
mod gui;
#[cfg(feature = "gui")]
mod i18n;
#[cfg(feature = "gui")]
mod keys;
#[cfg(feature = "gui")]
mod terminal;

fn daemon() {
    let output = Arc::new(Mutex::new(std::io::stdout()));
    #[cfg(feature = "gui")]
    let terminal = terminal::start(output.clone());
    let interests = watch::start(output.clone()).expect("native watcher initialization");
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(request) = serde_json::from_str::<Request>(&line) else {
            continue;
        };
        #[cfg(feature = "gui")]
        if matches!(
            request.operation,
            Operation::TerminalStart
                | Operation::TerminalKey { .. }
                | Operation::TerminalResize { .. }
                | Operation::TerminalScroll { .. }
        ) {
            let _ = terminal.send(request);
            continue;
        }
        match &request.operation {
            Operation::Watch { path, owner } => {
                let result =
                    fs::Root::new(&request.root.path()).and_then(|root| root.resolve(&path.path()));
                let payload = match result {
                    Ok(path) => {
                        interests.lock().unwrap().add(*owner, path);
                        Payload::Watching
                    }
                    Err(error) => Payload::Error(error),
                };
                watch::emit(
                    &output,
                    &Response::Reply {
                        id: request.id,
                        generation: request.generation,
                        payload,
                    },
                );
            }
            Operation::Unwatch { owner } => {
                interests.lock().unwrap().remove(*owner);
            }
            _ => {
                let output = output.clone();
                std::thread::spawn(move || {
                    let payload = fs::execute(&request);
                    watch::emit(
                        &output,
                        &Response::Reply {
                            id: request.id,
                            generation: request.generation,
                            payload,
                        },
                    );
                });
            }
        }
    }
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--daemon") {
        daemon();
        return;
    }
    #[cfg(feature = "gui")]
    {
        gui::run();
    }
    #[cfg(not(feature = "gui"))]
    {
        eprintln!("build with --features gui or run --daemon");
    }
}

#[cfg(feature = "gui")]
mod fonts;
