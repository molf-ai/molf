//! Driving a live molf window from outside, the way a test would read.
//!
//! Everything here goes through the accessibility bus — the same channel a
//! screen reader uses. There is no private back door into the application: a
//! test can only do what a person with assistive technology can do, and it
//! finds controls the way a person names them.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use atspi::{
    Role, State,
    connection::AccessibilityConnection,
    proxy::{
        accessible::{AccessibleProxy, ObjectRefExt},
        bus::StatusProxy,
        proxy_ext::ProxyExt,
    },
    zbus::Connection,
};

/// An attached application. Holds the bus, not a proxy: proxies borrow the
/// connection, and a session outlives any single lookup.
pub struct Session {
    conn: Connection,
    bus_name: String,
    path: String,
}

impl Session {
    /// Announce a screen reader, then find the application by name.
    ///
    /// The announcement is not a trick: `accesskit_unix` builds the tree only
    /// while assistive technology is attached, so a driver has to say it is
    /// one — exactly as Orca does.
    pub async fn attach(app: &str) -> Result<Self> {
        let session = Connection::session().await?;
        let status = StatusProxy::new(&session).await?;
        status.set_screen_reader_enabled(true).await?;
        status.set_is_enabled(true).await?;

        let a11y = AccessibilityConnection::new().await?;
        let conn = a11y.connection().clone();

        // The tree appears a frame after the announcement, so the first look
        // may legitimately come up empty.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let root = AccessibleProxy::builder(&conn)
                .destination("org.a11y.atspi.Registry")?
                .path("/org/a11y/atspi/accessible/root")?
                .build()
                .await?;

            for candidate in root.get_children().await.unwrap_or_default() {
                let bus_name = candidate.name().map(|n| n.to_string());
                let path = candidate.path().to_string();
                let Ok(proxy) = candidate.into_accessible_proxy(&conn).await else { continue };
                if proxy.name().await.unwrap_or_default().contains(app) {
                    return Ok(Self {
                        conn,
                        bus_name: bus_name.context("application without a bus name")?,
                        path,
                    });
                }
            }

            if Instant::now() > deadline {
                return Err(anyhow!("no application named {app:?} on the accessibility bus"));
            }
        }
    }

    fn proxy(&self, path: &str) -> impl Future<Output = atspi::zbus::Result<AccessibleProxy<'_>>> {
        AccessibleProxy::builder(&self.conn)
            .destination(self.bus_name.clone())
            .expect("bus name")
            .path(path.to_string())
            .expect("path")
            .build()
    }

    /// Find a control the way a person names it: by its label.
    pub async fn find(&self, label: &str) -> Result<Node<'_>> {
        self.search(|name, _| name == label)
            .await?
            .ok_or_else(|| anyhow!("nothing labelled {label:?}"))
    }

    /// Read the one node with a given role — the status bar, for instance.
    pub async fn text_of(&self, role: Role) -> Result<String> {
        let node = self
            .search(|_, node_role| node_role == role)
            .await?
            .ok_or_else(|| anyhow!("no node with role {role:?}"))?;
        node.label().await
    }

    /// Every tab, with whether it is the selected one.
    pub async fn tabs(&self) -> Result<Vec<(String, bool)>> {
        let mut out = Vec::new();
        let mut queue = vec![self.path.clone()];
        while let Some(path) = queue.pop() {
            let proxy = self.proxy(&path).await?;
            if proxy.get_role().await? == Role::PageTab {
                let selected = proxy.get_state().await?.contains(State::Selected);
                out.push((proxy.name().await.unwrap_or_default(), selected));
            }
            for child in proxy.get_children().await.unwrap_or_default() {
                queue.push(child.path().to_string());
            }
        }
        out.reverse();
        Ok(out)
    }

    /// Wait until the status bar says what it should, and report how long that
    /// took. Polling is honest here: one walk of a small tree is ~13 ms, and
    /// the application answers within one.
    pub async fn wait_for_status(&self, expected: &str) -> Result<Duration> {
        let started = Instant::now();
        loop {
            if let Ok(text) = self.text_of(Role::StatusBar).await
                && text == expected
            {
                return Ok(started.elapsed());
            }
            if started.elapsed() > Duration::from_secs(2) {
                let seen = self.text_of(Role::StatusBar).await.unwrap_or_default();
                return Err(anyhow!("status stayed {seen:?}, expected {expected:?}"));
            }
        }
    }

    async fn search(
        &self,
        matches: impl Fn(&str, Role) -> bool,
    ) -> Result<Option<Node<'_>>> {
        let mut queue = vec![self.path.clone()];
        while let Some(path) = queue.pop() {
            let proxy = self.proxy(&path).await?;
            let name = proxy.name().await.unwrap_or_default();
            let role = proxy.get_role().await.unwrap_or(Role::Invalid);
            if matches(&name, role) {
                return Ok(Some(Node { proxy }));
            }
            for child in proxy.get_children().await.unwrap_or_default() {
                queue.push(child.path().to_string());
            }
        }
        Ok(None)
    }
}

/// One control.
pub struct Node<'a> {
    proxy: AccessibleProxy<'a>,
}

impl Node<'_> {
    pub async fn label(&self) -> Result<String> {
        Ok(self.proxy.name().await?)
    }

    pub async fn role(&self) -> Result<Role> {
        Ok(self.proxy.get_role().await?)
    }

    pub async fn is_selected(&self) -> Result<bool> {
        Ok(self.proxy.get_state().await?.contains(State::Selected))
    }

    /// Press it. This is the application's own click handler, reached through
    /// the accessibility action — not a synthetic pointer event and not a
    /// private test hook.
    pub async fn click(&self) -> Result<()> {
        let action = self.proxy.proxies().await?.action().await?;
        action.do_action(0).await?;
        Ok(())
    }
}
