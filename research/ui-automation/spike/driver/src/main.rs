//! An outside driver: it sees the demo the way any assistive technology does,
//! over D-Bus, and does what a test would do — find a control by name, read the
//! tree, press the control, read the tree again.
//!
//! It exists to produce numbers, not to be a tool. The number that matters is
//! how long a full walk takes: AT-SPI answers one property per round trip, and
//! that is the whole argument for or against driving our window this way.
//!
//! Usage:
//!   molf-a11y-driver [--app <substring>] [--press <name>] [--dump]

use std::time::{Duration, Instant};

use atspi::{
    connection::AccessibilityConnection,
    proxy::{
        accessible::{AccessibleProxy, ObjectRefExt},
        bus::StatusProxy,
        proxy_ext::ProxyExt,
    },
};

/// Nothing is published until a client says a screen reader is running.
///
/// This is not a detail of the demo: `accesskit_unix` watches
/// `org.a11y.Status.ScreenReaderEnabled` on the session bus and only then
/// builds the tree, and GPUI in turn only fills the tree while the adapter is
/// active. So a driver has to announce itself the way Orca does — and the flag
/// is the switch that decides whether the whole channel exists.
async fn announce_screen_reader(on: bool) -> Result<(), Box<dyn std::error::Error>> {
    let session = atspi::zbus::Connection::session().await?;
    let status = StatusProxy::new(&session).await?;
    status.set_screen_reader_enabled(on).await?;
    status.set_is_enabled(on).await?;
    Ok(())
}

/// One node, flattened: this is all a test ever needs to locate something.
struct Node {
    depth: usize,
    name: String,
    role: String,
    children: usize,
}

struct Walk {
    nodes: Vec<Node>,
    calls: usize,
    took: Duration,
}

async fn walk(proxy: AccessibleProxy<'_>, conn: &atspi::zbus::Connection) -> Walk {
    let started = Instant::now();
    let mut nodes = Vec::new();
    let mut calls = 0usize;
    let mut queue = vec![(proxy, 0usize)];

    while let Some((node, depth)) = queue.pop() {
        // Three round trips per node — name, role, children — which is exactly
        // the cost being measured.
        let name = node.name().await.unwrap_or_default();
        let role = node
            .get_role()
            .await
            .map(|role| format!("{role:?}"))
            .unwrap_or_else(|_| "?".into());
        let children = node.get_children().await.unwrap_or_default();
        calls += 3;

        nodes.push(Node { depth, name, role, children: children.len() });

        for child in children.into_iter().rev() {
            if let Ok(child) = child.into_accessible_proxy(conn).await {
                queue.push((child, depth + 1));
            }
        }
    }

    Walk { nodes, calls, took: started.elapsed() }
}

/// The registry root: every application on the bus hangs off it.
async fn root(conn: &atspi::zbus::Connection) -> AccessibleProxy<'_> {
    AccessibleProxy::builder(conn)
        .destination("org.a11y.atspi.Registry")
        .expect("destination")
        .path("/org/a11y/atspi/accessible/root")
        .expect("path")
        .cache_properties(atspi::zbus::proxy::CacheProperties::No)
        .build()
        .await
        .expect("root proxy")
}

fn main() {
    let mut app_filter = "molf".to_string();
    let mut press: Option<String> = None;
    let mut dump = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--app" => app_filter = args.next().unwrap_or(app_filter),
            "--press" => press = args.next(),
            "--dump" => dump = true,
            // The flag is global and outlives the process that set it, so a
            // measurement of "no assistive technology" has to clear it first.
            // Turning it on without walking anything: other tools (xa11y and
            // friends) do not raise the flag themselves.
            "--on" => {
                futures_lite::future::block_on(async {
                    match announce_screen_reader(true).await {
                        Ok(()) => println!("screen reader flag set"),
                        Err(err) => println!("could not set the flag: {err}"),
                    }
                });
                return;
            }
            "--off" => {
                futures_lite::future::block_on(async {
                    match announce_screen_reader(false).await {
                        Ok(()) => println!("screen reader flag cleared"),
                        Err(err) => println!("could not clear the flag: {err}"),
                    }
                });
                return;
            }
            other => eprintln!("unknown argument: {other}"),
        }
    }

    futures_lite::future::block_on(async {
        if let Err(err) = announce_screen_reader(true).await {
            println!("could not announce a screen reader: {err}");
        } else {
            println!("announced a screen reader on the session bus");
            // The application needs a frame to notice and publish itself.
            std::thread::sleep(Duration::from_millis(1500));
        }

        let connected = Instant::now();
        let a11y = AccessibilityConnection::new().await.expect("accessibility bus");
        let conn = a11y.connection();
        println!("connected to the accessibility bus in {:.1} ms", connected.elapsed().as_secs_f64() * 1000.0);

        let root = root(conn).await;
        let apps = root.get_children().await.expect("applications");
        println!("applications on the bus: {}", apps.len());

        let mut target = None;
        for app in apps {
            let Ok(proxy) = app.into_accessible_proxy(conn).await else { continue };
            let name = proxy.name().await.unwrap_or_default();
            println!("  · {name}");
            if name.to_lowercase().contains(&app_filter.to_lowercase()) {
                target = Some(proxy);
            }
        }

        let Some(target) = target else {
            println!("no application matching {app_filter:?} — nothing to drive");
            return;
        };

        let first = walk(target.clone(), conn).await;
        println!(
            "walk: {} nodes, {} D-Bus calls, {:.1} ms ({:.2} ms per node)",
            first.nodes.len(),
            first.calls,
            first.took.as_secs_f64() * 1000.0,
            first.took.as_secs_f64() * 1000.0 / first.nodes.len().max(1) as f64
        );

        if dump {
            for node in &first.nodes {
                println!(
                    "{:indent$}{} · {} · {} children",
                    "",
                    node.role,
                    if node.name.is_empty() { "—" } else { &node.name },
                    node.children,
                    indent = node.depth * 2
                );
            }
        }

        let before_status = first
            .nodes
            .iter()
            .find(|n| n.role.eq_ignore_ascii_case("statusbar"))
            .map(|n| n.name.clone());

        if let Some(wanted) = press {
            // Find by name, the way a test names a control — no coordinates.
            let mut queue = vec![target.clone()];
            let mut pressed = false;
            while let Some(node) = queue.pop() {
                let name = node.name().await.unwrap_or_default();
                if name == wanted {
                    let started = Instant::now();
                    match node.proxies().await {
                        Ok(proxies) => match proxies.action().await {
                            Ok(action) => {
                                let actions = action.get_actions().await.unwrap_or_default();
                                let names: Vec<_> =
                                    actions.iter().map(|a| a.name.clone()).collect();
                                let ok = action.do_action(0).await.unwrap_or(false);
                                println!(
                                    "pressed {wanted:?}: {ok} · actions {names:?} · {:.1} ms",
                                    started.elapsed().as_secs_f64() * 1000.0
                                );
                            }
                            Err(err) => println!("{wanted:?} has no Action interface: {err}"),
                        },
                        Err(err) => println!("could not read interfaces of {wanted:?}: {err}"),
                    }
                    pressed = true;
                    break;
                }
                for child in node.get_children().await.unwrap_or_default() {
                    if let Ok(child) = child.into_accessible_proxy(conn).await {
                        queue.push(child);
                    }
                }
            }
            if !pressed {
                println!("no node named {wanted:?}");
            }

            // Whether the press landed is a question about the tree, not about
            // the return value of DoAction. How long it takes the tree to say
            // so is the number a test needs: it decides what "wait for the UI"
            // costs, and whether polling is good enough without an event
            // subscription.
            let waited = Instant::now();
            let mut settled = None;
            while waited.elapsed() < Duration::from_secs(2) {
                let now = walk(target.clone(), conn).await;
                let status = now
                    .nodes
                    .iter()
                    .find(|n| n.role.eq_ignore_ascii_case("statusbar"))
                    .map(|n| n.name.clone());
                if status.as_deref() != before_status.as_deref() {
                    settled = Some((waited.elapsed(), now.nodes.len(), status));
                    break;
                }
            }
            match settled {
                Some((took, nodes, status)) => println!(
                    "the tree caught up in {:.0} ms: {} nodes · status {:?}",
                    took.as_secs_f64() * 1000.0,
                    nodes,
                    status.unwrap_or_default()
                ),
                None => println!("the tree never changed within 2 s"),
            }
        }
    });
}
