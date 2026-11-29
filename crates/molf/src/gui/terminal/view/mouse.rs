//! The mouse and the wheel on a terminal (T5, T6, T8, T9): selecting, links,
//! reports to a program that asked for the mouse, scrolling and the thumb.

use super::*;

/// The wire's name for a button a person can press on a terminal. The wheel
/// is not here: it arrives as scroll events, not as a button.
pub(super) fn wire_button(button: MouseButton) -> Option<WireButton> {
    match button {
        MouseButton::Left => Some(WireButton::Left),
        MouseButton::Middle => Some(WireButton::Middle),
        MouseButton::Right => Some(WireButton::Right),
        _ => None,
    }
}

/// Whole steps out of travel that arrives in fractions; the rest is kept for
/// the next event. Zero travel is zero steps, in either direction.
pub(super) fn take_whole(debt: &mut f32, travel: f32) -> i32 {
    *debt += travel;
    let whole = debt.trunc();
    *debt -= whole;
    whole as i32
}

impl TerminalView {
    // ------------------------------------------------------------ the mouse

    pub(super) fn cols(&self) -> u16 {
        self.replica.screen.cols.max(self.grid.0)
    }

    /// The cell under a window position, in rows of the picture as it is
    /// drawn: from `at.top`, shifted up by the part of it scrolled past.
    pub(super) fn cell(&self, mut position: gpui_kit::Point<Pixels>) -> Cell {
        let rows = self.replica.screen.rows.len() as u16;
        let geometry = self.geometry.get();
        position.y += geometry.line_height * self.at.fraction;
        geometry.cell_at(position, self.cols(), rows.max(1))
    }

    pub(super) fn position(&self, position: gpui_kit::Point<Pixels>) -> Pos {
        let cell = self.cell(position);
        Pos { row: self.at.top + cell.row as u64, col: cell.col }
    }

    /// The cell under a window position and the half of it the pointer is
    /// over: what a selection needs to end at the nearest edge.
    pub(super) fn pointer(&self, position: gpui_kit::Point<Pixels>) -> (Pos, Side) {
        let cell = self.cell(position);
        let at = Pos { row: self.at.top + cell.row as u64, col: cell.col };
        (at, self.geometry.get().side_at(position, cell))
    }

    pub(super) fn row_at(&self, pos: Pos) -> Option<&Line> {
        self.replica.line_at(pos.row)
    }

    pub(super) fn link_at(&self, position: gpui_kit::Point<Pixels>, cx: &App) -> Option<(u64, Link)> {
        let at = self.position(position);
        let here = molf_platform::system::hostname();
        let link = links::link_at(self.row_at(at)?, at.col, here)?;
        self.opens_here(&link.url, cx).then_some((at.row, link))
    }

    /// The picture under a window position that a click would open (D365):
    /// the one drawn last there, and only while its pixels are here — a
    /// frame still waiting for them opens nothing. Where a picture lies and
    /// which is on top is every client's arithmetic (`images::place`).
    pub(super) fn picture_at(&self, position: gpui_kit::Point<Pixels>, cx: &App) -> Option<Placement> {
        if !self.look.show_images || self.replica.screen.images.is_empty() {
            return None;
        }
        let geometry = self.geometry.get();
        let inside = gpui_kit::Bounds::new(geometry.origin, geometry.size).contains(&position);
        let cell = (f32::from(geometry.cell_width), f32::from(geometry.line_height));
        if !inside || cell.0 <= 0.0 || cell.1 <= 0.0 {
            return None;
        }
        // From the top of the first row drawn, which is the part of it
        // scrolled past above the panel.
        let at = (
            f32::from(position.x - geometry.origin.x),
            f32::from(position.y - geometry.origin.y) + cell.1 * self.at.fraction,
        );
        // Among what the frame draws (`painted`): a picture the daemon has
        // no more, or one not yet said to be on its way, is not there to
        // hide the one under it.
        let now = cx.background_executor().now();
        let shell = shell::shell(cx).read(cx);
        let drawn = |placement: &Placement| match shell.picture(self.host, placement.image) {
            Look::Held(_) | Look::Unusable => true,
            Look::Coming { since, .. } => now >= since + picture::SHOWN_AFTER,
            Look::Gone | Look::Unknown => false,
        };
        let placement = *picture::under_where(&self.replica.screen.images, at, self.at.top, cell, drawn)?;
        // And of those, only a picture: its frame opens nothing.
        matches!(shell.picture(self.host, placement.image), Look::Held(_)).then_some(placement)
    }

    /// Whether a link of this session opens on this machine. A `file://`
    /// address is a file of the session's machine: opened here only when
    /// that machine is this one, since a daemon elsewhere writes paths of
    /// its own disk, and whatever lies at the same path here is something
    /// else (T8, spec/remote.md RM7). The session's own host, never
    /// the one the settings window happens to be about.
    pub fn opens_here(&self, url: &str, cx: &App) -> bool {
        let file = url.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("file://"));
        !file
            || crate::gui::shell::shell(cx).read(cx).machine_of(self.host).hostname == molf_platform::system::hostname()
    }

    /// Whether this click belongs to the program: it asked for the mouse, and
    /// the person is not holding shift to keep it (T9).
    pub(super) fn for_program(&self, shift: bool) -> bool {
        self.replica.screen.mouse && !shift && self.running()
    }

    pub(super) fn report_mouse(
        &self,
        kind: MouseKind,
        button: WireButton,
        modifiers: &gpui_kit::Modifiers,
        position: gpui_kit::Point<Pixels>,
        cx: &App,
    ) {
        let geometry = self.geometry.get();
        let (x, y) = geometry.local(position);
        self.send(
            InputEvent::Mouse(MouseInput {
                kind,
                button,
                mods: keys::modifiers(modifiers),
                x,
                y,
                cell_width: f32::from(geometry.cell_width),
                cell_height: f32::from(geometry.line_height),
            }),
            cx,
        );
    }

    pub(super) fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(button) = wire_button(event.button) else { return };
        // With the modifier, a click on a link opens it (T8) — before the
        // program is asked, as in Ghostty: agents such as Claude Code take
        // the mouse for the whole session, and a link that only opens with
        // shift held as well is a link nobody finds. Only what `links`
        // allows is a link at all; anywhere else the click is the program's.
        // A press begins a click of its own: the release of one that opened
        // something may never have come here — a picture's viewer lies over
        // the terminal by then.
        self.press_opened = false;
        if event.button == MouseButton::Left && event.modifiers.secondary() {
            if let Some((_, link)) = self.link_at(event.position, cx) {
                self.press_opened = true;
                cx.open_url(&link.url);
                return;
            }
            // A picture opens by the same rule (D365), and under a link the
            // link wins: it is the smaller of the two, and was put there on
            // purpose.
            if let Some(placement) = self.picture_at(event.position, cx) {
                self.press_opened = true;
                // Nothing here hears the pointer or the modifier while the
                // viewer is open: what they marked would stay marked.
                self.hovered_link = None;
                self.hovered_picture = None;
                cx.notify();
                let session = key(self.host, self.session);
                shell::later(cx, move |shell, cx| shell.view_picture(session, placement.image, cx));
                return;
            }
        }
        if self.for_program(event.modifiers.shift) {
            return self.report_mouse(MouseKind::Press, button, &event.modifiers, event.position, cx);
        }
        match event.button {
            MouseButton::Left => {
                // Without the modifier, a click is a selection.
                let (at, side) = self.pointer(event.position);
                let cols = self.cols();
                let row = self.row_at(at).cloned();
                if event.modifiers.shift
                    && let Some(selection) = self.selection.as_mut()
                {
                    selection.extend(at, side, row.as_deref(), cols);
                } else {
                    let granularity = match event.click_count {
                        2 => Granularity::Word,
                        n if n >= 3 => Granularity::Line,
                        _ => Granularity::Cell,
                    };
                    self.selection = Some(Selection::start(at, side, granularity, row.as_deref(), cols));
                }
                self.selecting = true;
                cx.notify();
            }
            MouseButton::Middle => {
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                if self.look.primary_selection
                    && let Some(text) = cx.read_from_primary().and_then(|item| item.text())
                {
                    self.paste_text(text, window, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.for_program(event.modifiers.shift) {
            // The link under the modifier is shown while the program has the
            // mouse too: a click there opens it rather than reaching the
            // program.
            self.hover(event.position, event.modifiers.secondary(), cx);
            let button = event.pressed_button.and_then(wire_button).unwrap_or(WireButton::None);
            return self.report_mouse(MouseKind::Motion, button, &event.modifiers, event.position, cx);
        }
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            let (at, side) = self.pointer(event.position);
            let cols = self.cols();
            let row = self.row_at(at).cloned();
            if let Some(selection) = self.selection.as_mut() {
                selection.extend(at, side, row.as_deref(), cols);
            }
            cx.notify();
            return;
        }
        self.hover(event.position, event.modifiers.secondary(), cx);
    }

    pub(super) fn hover(&mut self, position: gpui_kit::Point<Pixels>, modifier: bool, cx: &mut Context<Self>) {
        let link = modifier.then(|| self.link_at(position, cx)).flatten();
        // A link over a picture is what the click opens: only it is shown.
        let picture = (modifier && link.is_none()).then(|| self.picture_at(position, cx)).flatten();
        if link != self.hovered_link || picture != self.hovered_picture {
            self.hovered_link = link;
            self.hovered_picture = picture;
            cx.notify();
        }
    }

    pub(super) fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = window.mouse_position();
        self.hover(position, event.modifiers.secondary(), cx);
    }

    pub(super) fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left && std::mem::take(&mut self.press_opened) {
            return;
        }
        if self.for_program(event.modifiers.shift) {
            let Some(button) = wire_button(event.button) else { return };
            return self.report_mouse(MouseKind::Release, button, &event.modifiers, event.position, cx);
        }
        if self.selecting {
            self.selecting = false;
            if self.selection.as_ref().is_some_and(Selection::is_empty) {
                self.selection = None;
            }
            self.primary_from_selection(cx);
            if self.look.copy_on_select {
                self.copy_selection(cx);
            }
            cx.notify();
        }
    }

    /// The wheel moves the picture (T6), or, while a program has the mouse,
    /// goes to it as wheel buttons. The picture moves by what the trackpad
    /// reports, fractions of a row included, over the rows held around the
    /// viewport, and the daemon's viewport follows it a whole row at a
    /// time; a sideways swipe moves nothing.
    pub(super) fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let line_height = f32::from(self.geometry.get().line_height).max(1.0);
        // A notch of a wheel is a line; a trackpad's pixels are worth a notch
        // per row they cover.
        let (notches, rows) = match event.delta {
            ScrollDelta::Lines(delta) => (delta.y, delta.y * WHEEL_ROWS),
            ScrollDelta::Pixels(delta) => (f32::from(delta.y) / line_height, f32::from(delta.y) / line_height),
        };
        if self.for_program(event.modifiers.shift) {
            let whole = take_whole(&mut self.wheel_debt, notches);
            // Up is positive here, and WheelUp for the program.
            let button = if whole > 0 { WireButton::WheelUp } else { WireButton::WheelDown };
            for _ in 0..whole.unsigned_abs() {
                self.report_mouse(MouseKind::Press, button, &event.modifiers, event.position, cx);
            }
            return;
        }
        if rows == 0.0 {
            return;
        }
        // Wheel up is positive; up in history is negative rows.
        let (_, ask) = self.scroller.by(&self.replica, -f64::from(rows));
        self.ask(ask, cx);
        cx.notify();
        // Neither a wheel nor every platform's trackpad says when it has
        // stopped, momentum included; a pause long enough to be one does.
        self.settle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |view, cx| {
                let (_, ask) = view.scroller.settle(&view.replica);
                view.ask(ask, cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn ask(&self, ask: Option<ScrollTo>, cx: &App) {
        if let (Some(to), Some(client)) = (ask, self.client(cx).filter(|_| self.connected)) {
            client.send(Call::Scroll { session: self.session, to });
        }
    }

    /// A move of the viewport on purpose — a page, the ends, the scrollbar
    /// — is the daemon's to make, and the picture follows it.
    pub(super) fn scroll_to(&mut self, to: ScrollTo, cx: &mut Context<Self>) {
        self.scroller.release();
        self.settle = None;
        if let Some(client) = self.client(cx).filter(|_| self.connected) {
            client.send(Call::Scroll { session: self.session, to });
        }
    }

    pub(super) fn page(&self) -> i32 {
        (self.grid.1 as i32 - 1).max(1)
    }

    pub(super) fn on_scroll_page_up(&mut self, _: &ScrollPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(ScrollTo::By { rows: -self.page() }, cx);
    }
    pub(super) fn on_scroll_page_down(&mut self, _: &ScrollPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(ScrollTo::By { rows: self.page() }, cx);
    }
    pub(super) fn on_scroll_to_top(&mut self, _: &ScrollToTop, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(ScrollTo::Top, cx);
    }
    pub(super) fn on_scroll_to_bottom(&mut self, _: &ScrollToBottom, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_to(ScrollTo::Bottom, cx);
    }

    // ------------------------------------------------------------ the scrollbar

    pub(super) fn thumb(&self) -> Option<(f32, f32)> {
        let bar = self.replica.screen.scrollback;
        if bar.total == 0 || bar.len >= bar.total {
            return None;
        }
        let total = bar.total as f32;
        Some((bar.offset as f32 / total, (bar.len as f32 / total).max(0.04)))
    }

    pub(super) fn drag_thumb(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let geometry = self.geometry.get();
        let height = f32::from(geometry.size.height).max(1.0);
        let Some((_, length)) = self.thumb() else { return };
        let grab = self.thumb_grab.unwrap_or(0.5);
        let fraction = ((f32::from(y - geometry.origin.y) / height) - grab * length).clamp(0.0, 1.0 - length);
        let bar = self.replica.screen.scrollback;
        let row = (fraction / (1.0 - length).max(f32::EPSILON) * (bar.total - bar.len) as f32).round() as u64;
        self.scroll_to(ScrollTo::Row { row }, cx);
    }

    /// The scroll bar, its thumb at `start` for `length`, both fractions of
    /// the height. Its position and length come from the delta; dragging it
    /// is a call, like every other scroll (T6).
    pub(super) fn scrollbar(
        &self,
        start: f32,
        length: f32,
        color: gpui_kit::Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .id("scrollbar")
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(rems_from_px(10.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let geometry = this.geometry.get();
                    let height = f32::from(geometry.size.height).max(1.0);
                    let at = f32::from(event.position.y - geometry.origin.y) / height;
                    let inside = at >= start && at <= start + length;
                    this.thumb_grab = Some(if inside { (at - start) / length } else { 0.5 });
                    this.drag_thumb(event.position.y, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.thumb_grab.is_some() && event.pressed_button == Some(MouseButton::Left) {
                    this.drag_thumb(event.position.y, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.thumb_grab = None))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.thumb_grab = None))
            .child(
                div()
                    .absolute()
                    .right(rems_from_px(2.))
                    .w(rems_from_px(6.))
                    .top(gpui_kit::relative(start))
                    .h(gpui_kit::relative(length))
                    .rounded(rems_from_px(3.))
                    .bg(color),
            )
    }
}
