//! Acceptance across the actual WebSocket transport and PTY facade.
use anyhow::{Result, ensure};
use molf_client::Client;
use molf_proto::{Call, CallResult, Encoding, plugin::*};
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn request(client: &Client, request: PluginRequest) -> Result<PluginSnapshot> {
    match client.call(Call::Plugin { request }) {
        CallResult::Plugin { snapshot } => Ok(snapshot),
        other => anyhow::bail!("Unexpected reply: {other:?}"),
    }
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let (client, _updates) = Client::open_at(Path::new(&args[1]), Encoding::MessagePack)?;
    let view = request(
        &client,
        PluginRequest::Open {
            plugin: "runbook".into(),
            root: args[2].clone(),
        },
    )?;
    let snapshot = request(
        &client,
        PluginRequest::Action {
            view: view.view,
            epoch: view.epoch,
            nonce: 1,
            action: "slow".into(),
            value: String::new(),
            revision: 0,
        },
    )?;
    let row = snapshot
        .rows
        .iter()
        .find(|r| r.text.contains("running"))
        .expect("running operation");
    let log = row
        .buttons
        .iter()
        .find(|b| b.action.starts_with("log:"))
        .unwrap()
        .action
        .clone();
    let cancel = row
        .buttons
        .iter()
        .find(|b| b.action.starts_with("cancel:"))
        .unwrap()
        .action
        .clone();
    let snapshot = request(
        &client,
        PluginRequest::Action {
            view: view.view,
            epoch: view.epoch,
            nonce: 2,
            action: log,
            value: String::new(),
            revision: 0,
        },
    )?;
    let session = snapshot.reveal.expect("typed session effect");
    ensure!(session.cwd == args[2]);
    let deadline = Instant::now() + Duration::from_secs(5);
    let screen = loop {
        let result = client.call(Call::Attach {
            session: session.id,
            cols: 110,
            rows: 30,
            interval_ms: None,
        });
        if let CallResult::Screen { screen } = result {
            let text = screen
                .rows
                .iter()
                .flat_map(|r| &r.1)
                .map(|s| s.0.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if text.contains("Recipe: slow") {
                break text;
            }
        }
        ensure!(
            Instant::now() < deadline,
            "PTY must show actual streamed output"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    ensure!(
        screen.contains(&args[2]),
        "terminal must show the captured repository"
    );
    request(&client, PluginRequest::Close { view: view.view })?;
    let (other, _other_updates) = Client::open_at(Path::new(&args[1]), Encoding::Json)?;
    ensure!(matches!(
        other.call(Call::Plugin {
            request: PluginRequest::Poll { view: view.view }
        }),
        CallResult::Error { .. }
    ));
    let reopened = request(
        &other,
        PluginRequest::Open {
            plugin: "runbook".into(),
            root: args[2].clone(),
        },
    )?;
    ensure!(
        reopened
            .rows
            .iter()
            .any(|r| r.buttons.iter().any(|b| b.action == cancel)),
        "new view must see the same operation"
    );
    request(
        &other,
        PluginRequest::Action {
            view: reopened.view,
            epoch: reopened.epoch,
            nonce: 1,
            action: cancel,
            value: String::new(),
            revision: 0,
        },
    )?;
    client.call(Call::Kill {
        session: session.id,
    });
    println!(
        "PASS: MessagePack + JSON, typed reveal, real PTY output, captured root, close/reopen, explicit cancellation"
    );
    Ok(())
}
