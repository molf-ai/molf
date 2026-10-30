//! The person's login session as the system keeps it (D322) — the user's,
//! not one of molf's terminal sessions.
//!
//! On Linux that is the environment of the user's systemd, where the
//! compositor writes where its display is when it starts and takes it out
//! when it ends (`niri-session`, GNOME, Plasma): the place a program started
//! outside the graphical session finds it, as the portals do. It is read
//! over the session bus, as a client: `Environment` of
//! `org.freedesktop.systemd1.Manager`, the API `systemctl show-environment`
//! and gnome-session read. The property announces no change, so it is read
//! each time it is wanted. Elsewhere the system keeps no such environment:
//! macOS and Windows put a window on the session its process is in.
//!
//! What else the system says of the login — logind's lingering and its
//! inhibitors, which docs/plan/ wants — belongs here too, behind operations
//! like this one, with how they are reached kept inside.

use std::io;

/// The user's service manager, as this process can reach it.
#[derive(Debug, Clone)]
pub struct UserManager {
    #[cfg(target_os = "linux")]
    bus: Option<zbus::Address>,
}

impl UserManager {
    /// Found from this process's environment as it is now. A daemon asks
    /// before its environment becomes the login shell's, which names no bus.
    pub fn from_env() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            bus: linux::address(std::env::var_os("DBUS_SESSION_BUS_ADDRESS"), std::env::var_os("XDG_RUNTIME_DIR")),
        }
    }

    /// The session bus this manager is reached on, as D-Bus writes
    /// addresses: where the person's login session keeps its other services
    /// too — the keyring among them (plan restore.md, step 3).
    pub fn bus(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        return self.bus.as_ref().map(ToString::to_string);
        #[cfg(not(target_os = "linux"))]
        None
    }

    /// The manager's environment as `NAME=value` pairs, as it is now.
    /// `Ok(None)` where the system keeps none, or nothing names a way to
    /// it; an error when the way is there and no answer comes on it.
    pub fn environment(&self) -> io::Result<Option<Vec<(String, String)>>> {
        #[cfg(target_os = "linux")]
        return match &self.bus {
            Some(bus) => linux::environment(bus).map(Some),
            None => Ok(None),
        };
        #[cfg(not(target_os = "linux"))]
        Ok(None)
    }
}

#[cfg(target_os = "linux")]
impl UserManager {
    /// The manager on the bus at `address`, written as D-Bus writes
    /// addresses.
    pub fn on_bus(address: &str) -> io::Result<Self> {
        Ok(Self { bus: Some(zbus::Address::try_from(address).map_err(io::Error::other)?) })
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{ffi::OsString, io, path::PathBuf, time::Duration};

    use zbus::{
        Address, Proxy,
        address::{
            Transport,
            transport::{Unix, UnixSocket},
        },
        connection,
        proxy::{self, CacheProperties},
    };

    /// How long the whole exchange may take: connecting, the handshake and
    /// the read. A local bus answers in milliseconds; this is for one that
    /// accepts and then hangs — a bus stopping during a logout — so that
    /// whoever asked goes on. zbus's method timeout covers the read alone.
    const ANSWER: Duration = Duration::from_secs(1);

    /// The session bus as libsystemd and zbus look for it:
    /// `DBUS_SESSION_BUS_ADDRESS`, else `bus` in `XDG_RUNTIME_DIR`.
    pub(super) fn address(bus: Option<OsString>, runtime: Option<OsString>) -> Option<Address> {
        if let Some(bus) = bus.and_then(|bus| bus.into_string().ok()).filter(|bus| !bus.is_empty()) {
            return Address::try_from(bus.as_str()).ok();
        }
        let runtime = PathBuf::from(runtime.filter(|dir| !dir.is_empty())?);
        Some(Address::from(Transport::Unix(Unix::new(UnixSocket::File(runtime.join("bus"))))))
    }

    pub(super) fn environment(bus: &Address) -> io::Result<Vec<(String, String)>> {
        let ask = async { read(bus).await.map_err(io::Error::other) };
        let late = async {
            async_io::Timer::after(ANSWER).await;
            Err(io::Error::new(io::ErrorKind::TimedOut, format!("no answer on the session bus in {ANSWER:?}")))
        };
        let entries = async_io::block_on(futures_lite::future::or(ask, late))?;
        Ok(entries
            .iter()
            .filter_map(|entry| entry.split_once('='))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect())
    }

    async fn read(bus: &Address) -> zbus::Result<Vec<String>> {
        let connection = connection::Builder::address(bus.clone())?.build().await?;
        let manager: Proxy<'_> = proxy::Builder::new(&connection)
            .destination("org.freedesktop.systemd1")?
            .path("/org/freedesktop/systemd1")?
            .interface("org.freedesktop.systemd1.Manager")?
            // One read, not a cache kept up to date by signals.
            .cache_properties(CacheProperties::No)
            .build()
            .await?;
        manager.get_property("Environment").await
    }

    #[cfg(test)]
    mod tests {
        use std::{
            io::{BufRead, BufReader},
            os::unix::net::UnixListener,
            process::{Child, Command, Stdio},
            time::Instant,
        };

        use super::{super::UserManager, *};

        #[test]
        fn the_bus_is_the_variables_else_the_runtime_directorys() {
            let named = address(Some("unix:path=/run/user/7/bus".into()), Some("/elsewhere".into())).unwrap();
            assert_eq!(named.to_string(), "unix:path=/run/user/7/bus");
            let runtime = address(None, Some("/run/user/7".into())).unwrap();
            assert_eq!(runtime.to_string(), "unix:path=/run/user/7/bus");
            assert!(address(Some("".into()), None).is_none());
            assert!(address(None, None).is_none());
        }

        struct Bus(Child);

        impl Drop for Bus {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        fn bus() -> (Bus, String) {
            let mut daemon = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("dbus-daemon from the dev shell");
            let mut address = String::new();
            BufReader::new(daemon.stdout.take().unwrap()).read_line(&mut address).unwrap();
            (Bus(daemon), address.trim().to_string())
        }

        struct Manager(Vec<String>);

        #[zbus::interface(name = "org.freedesktop.systemd1.Manager")]
        impl Manager {
            #[zbus(property)]
            fn environment(&self) -> Vec<String> {
                self.0.clone()
            }
        }

        #[test]
        fn the_managers_environment_is_read_off_the_bus() {
            let (_bus, address) = bus();
            let manager = UserManager::on_bus(&address).unwrap();
            assert!(manager.environment().is_err(), "no manager on the bus yet");

            let environment = vec!["WAYLAND_DISPLAY=wayland-1".to_string(), "GTK_PATH=/a b=c".to_string()];
            let _served = zbus::blocking::connection::Builder::address(address.as_str())
                .unwrap()
                .name("org.freedesktop.systemd1")
                .unwrap()
                .serve_at("/org/freedesktop/systemd1", Manager(environment))
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(
                manager.environment().unwrap(),
                Some(vec![("WAYLAND_DISPLAY".into(), "wayland-1".into()), ("GTK_PATH".into(), "/a b=c".into())])
            );
        }

        /// A bus that takes the connection and never speaks: the handshake
        /// would wait for ever, and the deadline ends it.
        #[test]
        fn a_bus_that_never_answers_is_given_up_on() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("bus");
            let _listener = UnixListener::bind(&path).unwrap();
            let manager = UserManager::on_bus(&format!("unix:path={}", path.display())).unwrap();
            let asked = Instant::now();
            let error = manager.environment().unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut, "{error}");
            assert!(asked.elapsed() < ANSWER * 3, "{:?}", asked.elapsed());
        }
    }
}
