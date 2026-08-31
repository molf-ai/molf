//! The same three checks as the tests without a window — deliberately.
//!
//! Compare them side by side: there the assertions read the application's own
//! state (`w.panes`), here they read what the window tells the outside world.
//! One proves the logic is right, the other proves the built application is
//! alive on a real platform.
//!
//! They are `#[ignore]` because they need a running window: `cargo test` skips
//! them, and the runner that starts the window passes `--ignored`.

use anyhow::Result;
use molf_live::Workbench;

#[test]
#[ignore = "needs a running window"]
fn clicking_split_adds_a_pane() -> Result<()> {
    let app = Workbench::attach()?;
    app.reset()?;

    app.press("Split pane")?;
    let took = app.wait_status("2 panes, tab agent")?;

    println!("the window caught up in {:.0} ms", took.as_secs_f64() * 1000.0);
    Ok(())
}

#[test]
#[ignore = "needs a running window"]
fn clicking_a_tab_selects_it() -> Result<()> {
    let app = Workbench::attach()?;
    app.reset()?;

    assert_eq!(app.tabs()?, ["agent", "build", "shell"]);
    app.open_tab("build")?;
    app.wait_status("1 panes, tab build")?;
    Ok(())
}

#[test]
#[ignore = "needs a running window"]
fn panes_are_capped_at_four() -> Result<()> {
    let app = Workbench::attach()?;
    app.reset()?;

    for _ in 0..10 {
        app.press("Split pane")?;
    }
    app.wait_status("4 panes, tab agent")?;
    Ok(())
}
