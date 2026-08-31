//! The same scenario, but through `xa11y` instead of our own AT-SPI code.
//!
//! Note the selectors: xa11y normalises roles to one cross-platform set, so
//! our `Terminal` becomes `text_area` and our `StatusBar` becomes `status`.
//! That is the whole trade — one selector works on three systems, at the cost
//! of the platform's own vocabulary.
//!
//! The point is not the six checks — they already pass — but the question the
//! project has to answer once: do we keep our own driver, or lean on one crate
//! that speaks AT-SPI on Linux, AXUIElement on macOS and UI Automation on
//! Windows behind a single API.

use std::time::Duration;

use anyhow::{Result, anyhow};
use xa11y::{App, AppExt};

fn check(name: &str, ok: bool, detail: impl std::fmt::Display) -> usize {
    if ok {
        println!("  ✓ {name}");
        0
    } else {
        println!("  ✗ {name}: {detail}");
        1
    }
}

fn status(app: &App) -> Result<String> {
    let found = app.locator("status").elements()?;
    let first = found.first().ok_or_else(|| anyhow!("no status bar"))?;
    Ok(first.data().name.clone().unwrap_or_default())
}

fn main() -> Result<()> {
    let app = App::by_name("molf-a11y-demo", Duration::from_secs(5))?;
    let mut failed = 0;

    let tabs = app.locator("tab").elements()?;
    let names: Vec<_> =
        tabs.iter().filter_map(|t| t.data().name.clone()).collect();
    failed += check(
        "three tabs are open",
        names == ["agent", "build", "shell"],
        format!("{names:?}"),
    );

    failed += check(
        "the workspace starts with one pane",
        status(&app)? == "1 panes, tab agent",
        status(&app)?,
    );

    app.locator("button[name='Split pane']").press()?;
    std::thread::sleep(Duration::from_millis(100));
    failed += check(
        "pressing the button splits the workspace",
        status(&app)? == "2 panes, tab agent",
        status(&app)?,
    );

    app.locator("tab[name='build']").press()?;
    std::thread::sleep(Duration::from_millis(100));
    failed += check(
        "clicking a tab moves the selection",
        status(&app)? == "2 panes, tab build",
        status(&app)?,
    );

    let terminals = app.locator("[name*='Terminal']").elements()?;
    let seen: Vec<_> = terminals
        .iter()
        .map(|t| (format!("{:?}", t.data().role), t.data().name.clone().unwrap_or_default()))
        .collect();
    failed += check(
        "the new pane holds a terminal",
        seen.iter().any(|(_, name)| name == "Terminal in pane 2"),
        format!("{seen:?}"),
    );
    // Which role xa11y reports for our terminal is the interesting part: it
    // maps the platform's vocabulary onto its own, and a selector written
    // against the platform's name silently finds nothing.
    println!("    (xa11y sees the terminals as {seen:?})");

    if failed == 0 {
        println!("all checks passed");
        Ok(())
    } else {
        println!("{failed} checks failed");
        std::process::exit(1)
    }
}
