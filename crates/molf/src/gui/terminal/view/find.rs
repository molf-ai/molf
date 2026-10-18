//! Search in a terminal (T6): the field, the daemon's answers, the
//! matches on view.

use super::*;

pub(super) struct Search {
    pub(super) field: gpui_kit::Entity<InputState>,
    pub(super) revision: u64,
    /// `None` until the daemon has answered for the current query.
    pub(super) found: Option<bool>,
    /// By absolute row, so it stays on its text while the view scrolls.
    pub(super) current: Option<Match>,
    pub(super) _subscription: Subscription,
}

/// The visible matches of one query on one screen: found once per delta,
/// not once per frame.
pub(super) struct Matches {
    pub(super) query: String,
    pub(super) screen: u64,
    pub(super) found: Rc<[Match]>,
}

impl TerminalView {
    pub(super) fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder(t!("search-placeholder")));
            let subscription = cx.subscribe_in(&field, window, |this, _, event: &FieldEvent, _, cx| {
                if let FieldEvent::Change = event {
                    this.search_changed(cx);
                }
            });
            self.search = Some(Search { field, revision: 0, found: None, current: None, _subscription: subscription });
        }
        if let Some(search) = &self.search {
            let handle = search.field.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    pub(super) fn query(&self, cx: &App) -> String {
        self.search.as_ref().map(|s| s.field.read(cx).value().to_string()).unwrap_or_default()
    }

    pub(super) fn search_changed(&mut self, cx: &mut Context<Self>) {
        self.search_step(SearchDirection::Backward, cx);
    }

    /// The answer is taken in its place among the screens (`Shell::request`),
    /// and the daemon queues the screen it scrolled to ahead of it: by the
    /// time the match arrives, the copy shows the rows it speaks of, and its
    /// viewport row becomes an absolute one against the right offset.
    pub(super) fn search_step(&mut self, direction: SearchDirection, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let Some(search) = self.search.as_mut() else { return };
        search.revision += 1;
        search.current = None;
        if query.is_empty() {
            search.found = None;
            cx.notify();
            return;
        }
        let revision = search.revision;
        self.scroller.release();
        let call = Call::Search {
            session: self.session,
            incarnation: self.info.incarnation,
            query,
            query_revision: revision,
            direction,
        };
        let view = cx.entity().downgrade();
        let host = self.host;
        crate::gui::shell::later(cx, move |shell, _| {
            shell.request(host, call, move |_, result, cx| {
                let Some(view) = view.upgrade() else { return };
                view.update(cx, |view, cx| view.found(result, cx));
            });
        });
    }

    pub(super) fn found(&mut self, result: CallResult, cx: &mut Context<Self>) {
        let offset = self.replica.screen.scrollback.offset;
        let Some(search) = self.search.as_mut() else { return };
        // An answer to a query that has been replaced since scrolls nothing
        // and highlights nothing (T7).
        let CallResult::Match { query_revision, found } = result else { return };
        if query_revision != search.revision {
            return;
        }
        search.found = Some(found.is_some());
        search.current = found.map(|m| Match { row: offset + m.row as u64, col: m.col, len: m.len });
        cx.notify();
    }

    pub(super) fn on_find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.search_step(SearchDirection::Forward, cx);
    }
    pub(super) fn on_find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.search_step(SearchDirection::Backward, cx);
    }

    pub(super) fn on_close_search(&mut self, _: &CloseSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self.matches = None;
            if let Some(client) = self.client(cx) {
                client.send(Call::SearchClose { session: self.session });
            }
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Every occurrence of the query on the visible rows, found once per
    /// query and screen.
    pub(super) fn visible_matches(&mut self, cx: &App) -> Rc<[Match]> {
        let query = self.query(cx);
        if query.is_empty() {
            return Rc::from([]);
        }
        if let Some(cached) = self.matches.as_ref().filter(|m| m.query == query && m.screen == self.screen) {
            return cached.found.clone();
        }
        let screen = &self.replica.screen;
        let found: Rc<[Match]> = search::visible_matches(&screen.rows, screen.scrollback.offset, &query).into();
        self.matches = Some(Matches { query, screen: self.screen, found: found.clone() });
        found
    }

    /// The search field over the terminal, while there is one.
    pub(super) fn search_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let search = self.search.as_ref()?;
        let theme = cx.theme();
        let status = match search.found {
            Some(false) => Some(t!("search-no-match")),
            _ => None,
        };
        Some(
            h_flex()
                .debug_selector(|| "search-bar".to_string())
                .key_context("SearchBar")
                .on_action(cx.listener(Self::on_find_next))
                .on_action(cx.listener(Self::on_find_previous))
                .on_action(cx.listener(Self::on_close_search))
                .w_full()
                .gap(rems_from_px(6.))
                .p(rems_from_px(4.))
                .border_b_1()
                .border_color(theme.border)
                .items_center()
                // A small field is a pill (D287).
                .child(div().flex_1().child(Input::new(&search.field).small().rounded_full()))
                .when_some(status, |el, text| {
                    el.child(div().text_xs().text_color(theme.muted_foreground).child(SharedString::from(text)))
                })
                .child(
                    Button::new("search-close")
                        .icon(IconName::Close)
                        .ghost()
                        .xsmall()
                        .tooltip(t!("search-close"))
                        .on_click(cx.listener(|this, _, window, cx| this.on_close_search(&CloseSearch, window, cx))),
                ),
        )
    }
}
