//! Structure: what the window exposes to anything looking from outside.

#[cfg(test)]
mod tests {
    use crate::integ as h;

    #[test]
    #[ignore = "needs a running window"]
    fn the_workspace_exposes_its_tabs() {
        let app = h::app_root();

        let names: Vec<_> = app
            .locator("tab")
            .elements()
            .expect("tabs")
            .iter()
            .filter_map(|tab| tab.data().name.clone())
            .collect();

        assert_eq!(names, ["agent", "build", "shell"]);
    }

    #[test]
    #[ignore = "needs a running window"]
    fn every_pane_holds_a_terminal() {
        let app = h::app_root();
        h::reset(&app);
        app.locator("button[name='Split pane']").press().expect("press");
        h::wait_status(&app, "2 panes, tab agent");

        let terminals = app
            .locator("[name*='Terminal in pane']")
            .elements()
            .expect("terminals");

        assert_eq!(terminals.len(), 2, "one terminal per pane. App: {app}");
    }

    #[test]
    #[ignore = "needs a running window"]
    fn the_split_control_is_a_button() {
        let app = h::app_root();

        // Fails loudly if someone assembles the control by hand and it stops
        // being a button to the outside world.
        let button = h::one(&app, "button[name='Split pane']");
        assert_eq!(format!("{:?}", button.data().role), "Button");
    }
}
