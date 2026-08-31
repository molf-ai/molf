//! What a test against a live window looks like.
//!
//! Nothing here knows about pixels, coordinates or our internals: it names
//! controls the way a person names them and asks the application what it says
//! about itself.

use anyhow::Result;
use atspi::Role;
use molf_a11y_driver::Session;

fn check(name: &str, ok: bool, detail: impl std::fmt::Display) -> bool {
    if ok {
        println!("  ✓ {name}");
    } else {
        println!("  ✗ {name}: {detail}");
    }
    ok
}

fn main() -> Result<()> {
    futures_lite::future::block_on(async {
        let app = Session::attach("molf").await?;
        let mut failed = 0;

        let tabs = app.tabs().await?;
        let names: Vec<_> = tabs.iter().map(|(name, _)| name.as_str()).collect();
        failed += !check(
            "three tabs are open, the first one selected",
            names == ["agent", "build", "shell"] && tabs[0].1,
            format!("{tabs:?}"),
        ) as usize;

        let status = app.text_of(Role::StatusBar).await?;
        failed += !check(
            "the workspace starts with one pane",
            status == "1 panes, tab agent",
            format!("status says {status:?}"),
        ) as usize;

        let button = app.find("Split pane").await?;
        failed += !check(
            "the split control is a button",
            button.role().await? == Role::Button,
            format!("{:?}", button.role().await?),
        ) as usize;

        button.click().await?;
        let took = app.wait_for_status("2 panes, tab agent").await?;
        failed += !check(
            "pressing it splits the workspace",
            true,
            "",
        ) as usize;
        println!("    (the window caught up in {:.0} ms)", took.as_secs_f64() * 1000.0);

        app.find("build").await?.click().await?;
        app.wait_for_status("2 panes, tab build").await?;
        let tabs = app.tabs().await?;
        failed += !check(
            "clicking a tab moves the selection",
            tabs.iter().find(|(name, _)| name == "build").map(|(_, sel)| *sel) == Some(true)
                && !tabs[0].1,
            format!("{tabs:?}"),
        ) as usize;

        let terminal = app.find("Terminal in pane 2").await?;
        failed += !check(
            "the new pane holds a terminal",
            terminal.role().await? == Role::Terminal,
            format!("{:?}", terminal.role().await?),
        ) as usize;

        if failed == 0 {
            println!("all checks passed");
            Ok(())
        } else {
            println!("{failed} checks failed");
            std::process::exit(1)
        }
    })
}
