//! Action dispatch: pressing controls the way a person would.

#[cfg(test)]
mod tests {
    use crate::integ as h;

    #[test]
    #[ignore = "needs a running window"]
    fn pressing_split_adds_a_pane() {
        let app = h::app_root();
        h::reset(&app);

        app.locator("button[name='Split pane']").press().expect("press");

        let took = h::wait_status(&app, "2 panes, tab agent");
        println!("the window caught up in {:.0} ms", took.as_secs_f64() * 1000.0);
    }

    #[test]
    #[ignore = "needs a running window"]
    fn pressing_a_tab_selects_it() {
        let app = h::app_root();
        h::reset(&app);

        app.locator("tab[name='build']").press().expect("press");

        h::wait_status(&app, "1 panes, tab build");
    }

    #[test]
    #[ignore = "needs a running window"]
    fn panes_are_capped_at_four() {
        let app = h::app_root();
        h::reset(&app);

        for _ in 0..10 {
            app.locator("button[name='Split pane']").press().expect("press");
        }

        h::wait_status(&app, "4 panes, tab agent");
    }
}
