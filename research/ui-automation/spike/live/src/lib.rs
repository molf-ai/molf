//! Driving a running molf window from outside.
//!
//! The tests below it never touch our types: they see exactly what a person
//! with a screen reader sees — controls with roles and labels — and act through
//! the same channel. That is the point of this layer. If a control cannot be
//! reached from here, it cannot be reached by assistive technology either.

use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use xa11y::{App, AppExt};

/// The application, addressed the way its users address it.
pub struct Workbench {
    app: App,
}

impl Workbench {
    /// Attach to a running window. Polls, because the window may still be
    /// registering itself with the platform when the test starts.
    pub fn attach() -> Result<Self> {
        Ok(Self {
            app: App::by_name("molf-a11y-demo", Duration::from_secs(5))?,
        })
    }

    pub fn press(&self, label: &str) -> Result<()> {
        self.app.locator(&format!("button[name='{label}']")).press()?;
        Ok(())
    }

    pub fn open_tab(&self, label: &str) -> Result<()> {
        self.app.locator(&format!("tab[name='{label}']")).press()?;
        Ok(())
    }

    pub fn tabs(&self) -> Result<Vec<String>> {
        Ok(self
            .app
            .locator("tab")
            .elements()?
            .iter()
            .filter_map(|tab| tab.data().name.clone())
            .collect())
    }

    /// What the window says about itself. The status bar is the one place
    /// where the layout is stated in words, so tests assert against it instead
    /// of counting nodes.
    pub fn status(&self) -> Result<String> {
        let found = self.app.locator("status").elements()?;
        let first = found.first().ok_or_else(|| anyhow!("no status bar"))?;
        Ok(first.data().name.clone().unwrap_or_default())
    }

    /// Wait until the status says what it should, and report how long it took.
    pub fn wait_status(&self, expected: &str) -> Result<Duration> {
        let started = Instant::now();
        loop {
            let seen = self.status()?;
            if seen == expected {
                return Ok(started.elapsed());
            }
            if started.elapsed() > Duration::from_secs(2) {
                return Err(anyhow!("status stayed {seen:?}, expected {expected:?}"));
            }
        }
    }

    /// Back to a known layout: the tests share one window, so each of them
    /// starts by putting it back.
    pub fn reset(&self) -> Result<()> {
        self.press("Reset layout")?;
        self.wait_status("1 panes, tab agent")?;
        Ok(())
    }
}
