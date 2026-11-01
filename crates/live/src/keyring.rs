//! A Secret Service of the test's own: a session bus and a
//! `gnome-keyring-daemon` on it, in folders of their own — never the
//! person's bus, never the person's keyrings (spec/daemon.md DM12b). No
//! display: the keyring is asked as the daemon asks it, and what needs a
//! password window (Unlock…) is the owner's check (spec/plan README).

use std::{
    collections::HashMap,
    io::Write as _,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use zbus::{
    blocking::{Connection, connection::Builder},
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

use crate::procs::Proc;

const READY: Duration = Duration::from_secs(15);
const SECRETS: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE: &str = "org.freedesktop.Secret.Service";

/// What molf's item is found by (`molf_restore::keys::secret_service`).
pub const ATTRIBUTES: [(&str, &str); 2] = [("application", "molf"), ("purpose", "session-output")];

pub struct SecretService {
    /// For the daemon's `bus` and for this test's own calls.
    pub bus: String,
    connection: Connection,
    root: PathBuf,
    // The keyring before its bus.
    _keyring: Proc,
    _bus: Proc,
}

/// How the keyring starts.
pub enum Start {
    /// `--unlock`: a login keyring, open, the default collection.
    Unlocked,
    /// No password given: no collection at all, so no default one.
    Empty,
}

impl SecretService {
    pub fn start(how: Start) -> SecretService {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SERIAL: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "molf-live-keyring-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        for dir in ["data", "run", "home", "config"] {
            std::fs::create_dir_all(root.join(dir)).expect("the temporary folder is writable");
        }
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(root.join("run"), std::fs::Permissions::from_mode(0o700));
        }
        let sealed = |command: &mut Command| {
            command
                .env("HOME", root.join("home"))
                .env("XDG_DATA_HOME", root.join("data"))
                .env("XDG_CONFIG_HOME", root.join("config"))
                .env("XDG_RUNTIME_DIR", root.join("run"))
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("GNOME_KEYRING_CONTROL")
                .env_remove("SSH_AUTH_SOCK");
        };
        let mut daemon = Command::new("dbus-daemon");
        daemon.args(["--session", "--nofork", "--print-address=1"]).env_remove("DBUS_SESSION_BUS_ADDRESS");
        sealed(&mut daemon);
        let mut bus =
            Proc::spawn("dbus-daemon", daemon.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()));
        let address = bus.first_line(READY);

        let mut command = Command::new("gnome-keyring-daemon");
        command.args(["--foreground", "--components=secrets"]).env("DBUS_SESSION_BUS_ADDRESS", &address);
        if matches!(how, Start::Unlocked) {
            command.arg("--unlock");
        }
        sealed(&mut command);
        let mut keyring = Proc::spawn(
            "gnome-keyring-daemon",
            command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()),
        );
        let mut stdin = keyring.take_stdin().expect("piped");
        if matches!(how, Start::Unlocked) {
            stdin.write_all(b"molf-test-password").expect("the password is read");
        }
        drop(stdin);

        let connection = Builder::address(address.as_str())
            .and_then(|builder| builder.build())
            .unwrap_or_else(|err| panic!("could not connect to {address}: {err}"));
        wait_for_name(&connection, SECRETS);
        let service = SecretService { bus: address, connection, root, _keyring: keyring, _bus: bus };
        if matches!(how, Start::Unlocked) {
            service.make_login_default();
        }
        service
    }

    fn call<
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: serde::de::DeserializeOwned + zbus::zvariant::Type,
    >(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> R {
        self.connection
            .call_method(Some(SECRETS), path, Some(interface), method, body)
            .unwrap_or_else(|err| panic!("{interface}.{method}: {err}"))
            .body()
            .deserialize()
            .unwrap_or_else(|err| panic!("{interface}.{method} answered: {err}"))
    }

    /// The default collection, if there is one.
    pub fn default_collection(&self) -> Option<OwnedObjectPath> {
        let path: OwnedObjectPath = self.call(SERVICE_PATH, SERVICE, "ReadAlias", &("default",));
        (path.as_str() != "/").then_some(path)
    }

    /// gnome-keyring makes the login keyring the default one when it makes
    /// it; where it did not, it is made so here.
    fn make_login_default(&self) {
        let deadline = Instant::now() + READY;
        loop {
            if self.default_collection().is_some() {
                return;
            }
            let login = ObjectPath::try_from("/org/freedesktop/secrets/collection/login").unwrap();
            let set = self.connection.call_method(
                Some(SECRETS),
                SERVICE_PATH,
                Some(SERVICE),
                "SetAlias",
                &("default", &login),
            );
            if set.is_ok() && self.default_collection().is_some() {
                return;
            }
            assert!(Instant::now() < deadline, "no default collection after --unlock");
            std::thread::sleep(crate::POLL);
        }
    }

    /// Locks the default collection, as the person's screen lock would.
    pub fn lock(&self) {
        let collection = self.default_collection().expect("a default collection");
        let _: (Vec<OwnedObjectPath>, OwnedObjectPath) = self.call(SERVICE_PATH, SERVICE, "Lock", &(vec![collection],));
    }

    /// Items under molf's name in the default collection.
    pub fn items(&self) -> Vec<OwnedObjectPath> {
        let Some(collection) = self.default_collection() else { return Vec::new() };
        let attributes: HashMap<&str, &str> = ATTRIBUTES.into_iter().collect();
        self.call(collection.as_str(), "org.freedesktop.Secret.Collection", "SearchItems", &(attributes,))
    }

    /// An item under molf's name holding `secret`, put there by somebody
    /// else.
    pub fn put(&self, secret: &[u8]) {
        let collection = self.default_collection().expect("a default collection");
        let (_, session): (OwnedValue, OwnedObjectPath) =
            self.call(SERVICE_PATH, SERVICE, "OpenSession", &("plain", Value::from("")));
        let attributes: HashMap<&str, &str> = ATTRIBUTES.into_iter().collect();
        let mut properties: HashMap<&str, Value> = HashMap::new();
        properties.insert("org.freedesktop.Secret.Item.Label", Value::from("not molf's key"));
        properties.insert("org.freedesktop.Secret.Item.Attributes", Value::from(attributes));
        let secret = (session, Vec::<u8>::new(), secret.to_vec(), "application/octet-stream");
        let _: (OwnedObjectPath, OwnedObjectPath) = self.call(
            collection.as_str(),
            "org.freedesktop.Secret.Collection",
            "CreateItem",
            &(properties, secret, false),
        );
    }
}

impl Drop for SecretService {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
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
        assert!(started.elapsed() < READY, "{name} never appeared on the bus");
        std::thread::sleep(crate::POLL);
    }
}
