//! The sealed environment one test runs its application in: a display, a
//! session bus and an accessibility bus that belong to this test alone, so
//! tests run side by side and none of them reaches the person's desktop.
//!
//! All three, always. A private session bus *without* an accessibility stack
//! is not neutral: the bus activates `org.a11y.Bus` from the machine's
//! service files on the first request, the launcher it starts cannot bring up
//! a registry, and AccessKit panics on the error inside the application (seen
//! in the archive with the first scenario on a bare bus).

use std::{
    collections::HashMap,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Arc, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use zbus::{
    blocking::{Connection, connection::Builder},
    zvariant::{OwnedValue, Value},
};

use crate::procs::{self, Proc};

/// How long a server of the environment gets to come up.
const READY: Duration = Duration::from_secs(15);

/// The screen the tests draw on. Large enough for two windows side by side
/// and a release point outside both.
pub const SCREEN: (u32, u32) = (1600, 1000);

/// A system notification the application sent, as the server received it.
#[derive(Clone, Debug)]
pub struct Notification {
    /// The server's id: a new one, or the one it replaces.
    pub id: u32,
    pub replaces_id: u32,
    pub app_name: String,
    pub app_icon: String,
    /// The `desktop-entry` hint.
    pub desktop_entry: Option<String>,
    pub summary: String,
    pub body: String,
    /// Taken back by the application (`CloseNotification`).
    pub closed: bool,
}

pub struct Env {
    /// `:N`, for `DISPLAY`.
    pub display: String,
    /// For `DBUS_SESSION_BUS_ADDRESS`.
    pub bus: String,
    notifications: Arc<Mutex<Vec<Notification>>>,
    /// The bus's own data and runtime folders (`Sandbox`).
    pub sandbox: PathBuf,
    // Dropped in this order: the server's connection before the bus, the
    // accessibility daemons before the bus they talk on, the display last,
    // the folders of what the bus started after all of them.
    _notification_server: Connection,
    _registry: Proc,
    _launcher: Proc,
    _bus: Proc,
    _display: Proc,
    _sandbox: Sandbox,
}

/// Folders a test's bus gives whatever it starts on demand — the keyring
/// above all. The bus activates services from the machine's own files, and
/// `gnome-keyring-daemon` started on it would otherwise open the person's
/// keyrings (`~/.local/share/keyrings`) and find their running daemon by
/// its control socket in `XDG_RUNTIME_DIR` (spec/daemon.md DM12b: a test never
/// touches the person's keyring).
struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Sandbox {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SERIAL: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "molf-live-bus-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        for dir in ["data", "run", "home"] {
            std::fs::create_dir_all(root.join(dir)).expect("the temporary folder is writable");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(root.join("run"), std::fs::Permissions::from_mode(0o700));
        }
        Sandbox(root)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Env {
    pub fn start() -> Env {
        preflight();
        let display = display();
        let sandbox = Sandbox::new();
        let (bus, bus_address) = bus(&sandbox.0);
        let (launcher, registry) = accessibility(&bus_address, &display.1);
        let notifications = Arc::new(Mutex::new(Vec::new()));
        let server = notification_server(&bus_address, notifications.clone());
        Env {
            display: display.1,
            bus: bus_address,
            notifications,
            sandbox: sandbox.0.clone(),
            _sandbox: sandbox,
            _notification_server: server,
            _registry: registry,
            _launcher: launcher,
            _bus: bus,
            _display: display.0,
        }
    }

    /// Points a process at this environment and away from the person's own.
    pub fn apply(&self, command: &mut Command) {
        command
            .env("DISPLAY", &self.display)
            // GPUI prefers Wayland whenever this is set; the person's own
            // compositor must not get the window.
            .env_remove("WAYLAND_DISPLAY")
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus)
            // A shortcut past the session bus straight to the desktop's
            // accessibility bus, if the person's session exports one.
            .env_remove("AT_SPI_BUS_ADDRESS");
    }

    /// Every system notification so far, oldest first.
    pub fn notifications(&self) -> Vec<Notification> {
        self.notifications.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// An xa11y provider on this test's accessibility bus.
    ///
    /// xa11y finds the bus only through `DBUS_SESSION_BUS_ADDRESS` of its own
    /// process, and tests of one binary share a process. So the variable is
    /// set for the moment the provider connects, under a lock every test
    /// shares; the connection it makes is its own from then on. The other
    /// readers of the environment in this process are `std` (which takes its
    /// own lock) and pure-Rust D-Bus and X clients — nothing reads it through
    /// libc behind `std`'s back.
    pub fn provider(&self) -> Arc<dyn xa11y::Provider> {
        static CONNECTING: Mutex<()> = Mutex::new(());
        let _guard = CONNECTING.lock().unwrap_or_else(PoisonError::into_inner);
        let before = std::env::var_os("DBUS_SESSION_BUS_ADDRESS");
        // SAFETY: see above; every writer of this variable holds the lock.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &self.bus) };
        let provider = xa11y::create_provider();
        match before {
            // SAFETY: as above.
            Some(value) => unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", value) },
            None => unsafe { std::env::remove_var("DBUS_SESSION_BUS_ADDRESS") },
        }
        provider.unwrap_or_else(|err| panic!("no accessibility provider on {}: {err}", self.bus))
    }
}

/// A missing environment says so in one line, not as a timeout deep inside
/// D-Bus.
fn preflight() {
    let missing: Vec<&str> = ["Xvfb", "dbus-daemon", "xdotool", "xclip", "import"]
        .into_iter()
        .filter(|tool| !procs::on_path(tool))
        .chain(std::env::var_os("MOLF_ATSPI_LIBEXEC").is_none().then_some("MOLF_ATSPI_LIBEXEC"))
        .collect();
    assert!(missing.is_empty(), "run inside `nix develop`: {} missing", missing.join("/"));
}

fn display() -> (Proc, String) {
    let (width, height) = SCREEN;
    let mut server = Proc::spawn(
        "Xvfb",
        Command::new("Xvfb")
            // The server picks the first free display and writes its number
            // to fd 1 once it accepts connections: tests side by side never
            // collide on a number, and nothing sleeps.
            .args(["-displayfd", "1"])
            .args(["-screen", "0", &format!("{width}x{height}x24")])
            .args(["-ac", "-nolisten", "tcp"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    );
    let number = server.first_line(READY);
    let number: u32 = number.parse().unwrap_or_else(|_| panic!("Xvfb printed {number:?}, not a display number"));
    (server, format!(":{number}"))
}

fn bus(sandbox: &std::path::Path) -> (Proc, String) {
    let mut daemon = Proc::spawn(
        "dbus-daemon",
        Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            // Inherited by every service the bus activates (`Sandbox`).
            .env("XDG_DATA_HOME", sandbox.join("data"))
            .env("XDG_RUNTIME_DIR", sandbox.join("run"))
            .env("HOME", sandbox.join("home"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    );
    let address = daemon.first_line(READY);
    (daemon, address)
}

/// The AT-SPI bus launcher, its registry, and the two flags that make a
/// window publish a tree at all. The order follows xa11y's own harness; each
/// daemon is asked for by name on the bus instead of being given a second.
fn accessibility(bus: &str, display: &str) -> (Proc, Proc) {
    let libexec = PathBuf::from(std::env::var_os("MOLF_ATSPI_LIBEXEC").expect("checked in preflight"));
    let daemon = |name: &str, args: &[&str]| {
        Proc::spawn(
            name,
            Command::new(libexec.join(name))
                .args(args)
                .env("DBUS_SESSION_BUS_ADDRESS", bus)
                .env("DISPLAY", display)
                .env_remove("WAYLAND_DISPLAY")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
    };
    let session = connect(bus);

    let launcher = daemon("at-spi-bus-launcher", &["--launch-immediately"]);
    wait_for_name(&session, "org.a11y.Bus");

    let registry = daemon("at-spi2-registryd", &[]);
    let address: String = session
        .call_method(Some("org.a11y.Bus"), "/org/a11y/bus", Some("org.a11y.Bus"), "GetAddress", &())
        .expect("org.a11y.Bus.GetAddress")
        .body()
        .deserialize()
        .expect("an address");
    wait_for_name(&connect(&address), "org.a11y.atspi.Registry");

    // The two properties AccessKit watches: a window publishes its tree only
    // while they say somebody is looking. Written and read back: the launcher
    // takes its initial values from the person's desktop settings, and a
    // write it ignored would make a test pass or fail for reasons not its own.
    for property in ["IsEnabled", "ScreenReaderEnabled"] {
        session
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.freedesktop.DBus.Properties"),
                "Set",
                &("org.a11y.Status", property, Value::Bool(true)),
            )
            .unwrap_or_else(|err| panic!("could not set org.a11y.Status.{property}: {err}"));
        let reply = session
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.a11y.Status", property),
            )
            .unwrap_or_else(|err| panic!("could not read org.a11y.Status.{property} back: {err}"));
        let value: OwnedValue = reply.body().deserialize().expect("a variant");
        assert_eq!(bool::try_from(value).ok(), Some(true), "org.a11y.Status.{property} did not stay true");
    }
    (launcher, registry)
}

fn connect(address: &str) -> Connection {
    Builder::address(address)
        .and_then(|builder| builder.build())
        .unwrap_or_else(|err| panic!("could not connect to {address}: {err}"))
}

fn wait_for_name(connection: &Connection, name: &str) {
    let started = Instant::now();
    loop {
        let owned: bool = connection
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "NameHasOwner",
                &(name,),
            )
            .and_then(|reply| reply.body().deserialize())
            .unwrap_or(false);
        if owned {
            return;
        }
        assert!(started.elapsed() < READY, "{name} did not appear on the bus within {READY:?}");
        thread::sleep(Duration::from_millis(25));
    }
}

/// The desktop's notification server, as far as the application can tell:
/// it records what it is sent and shows nothing. The window sends its
/// notifications over this interface; without a server on the private bus
/// they would vanish and nothing could be asserted. Every call is kept, a
/// replacement too, so a test sees the history rather than the screen.
struct NotificationServer {
    received: Arc<Mutex<Vec<Notification>>>,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl NotificationServer {
    #[allow(clippy::too_many_arguments, reason = "the signature is the protocol's")]
    fn notify(
        &mut self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        _actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        _expire_timeout: i32,
    ) -> u32 {
        let mut received = self.received.lock().unwrap_or_else(PoisonError::into_inner);
        let replaced = received.iter().any(|n| n.id == replaces_id && !n.closed);
        let id = if replaced { replaces_id } else { received.iter().map(|n| n.id).max().unwrap_or(0) + 1 };
        let desktop_entry = hints.get("desktop-entry").and_then(|v| String::try_from(v.clone()).ok());
        received.push(Notification {
            id,
            replaces_id,
            app_name,
            app_icon,
            desktop_entry,
            summary,
            body,
            closed: false,
        });
        id
    }

    fn get_capabilities(&self) -> Vec<String> {
        vec!["body".into(), "actions".into()]
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        ("molf-live".into(), "molf".into(), "0".into(), "1.2".into())
    }

    fn close_notification(&self, id: u32) {
        let mut received = self.received.lock().unwrap_or_else(PoisonError::into_inner);
        for note in received.iter_mut().filter(|n| n.id == id) {
            note.closed = true;
        }
    }
}

fn notification_server(bus: &str, received: Arc<Mutex<Vec<Notification>>>) -> Connection {
    Builder::address(bus)
        .and_then(|builder| builder.name("org.freedesktop.Notifications"))
        .and_then(|builder| builder.serve_at("/org/freedesktop/Notifications", NotificationServer { received }))
        .and_then(|builder| builder.build())
        .unwrap_or_else(|err| panic!("could not serve notifications on {bus}: {err}"))
}
