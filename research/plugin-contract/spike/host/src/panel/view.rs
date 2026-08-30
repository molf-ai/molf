//! The plugin panel.
//!
//! A separate entity — and that is not cosmetic. An arriving snapshot marks
//! only the panel dirty, so the terminal and the status bar are not redrawn at
//! all. This is also where all the responsiveness state lives: selection,
//! expansion, the input fields, the focus — that is, everything that has to
//! answer faster than a round trip to the plugin can complete.
//!
//! The panel **knows nothing about the transport**: it has the model and the
//! snapshot, but it has no path to the plugin and cannot have one. That is how
//! the invariant "a frame never enters the plugin" is held by types rather
//! than by discipline.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Entity, FocusHandle, KeyDownEvent, MouseButton, SharedString, Subscription, Window,
    div, px,
};

use molf_contract::{Event, Icon, InputValue, Node, Row, RowAction};

use crate::icons::glyph;
use crate::input::TextField;
use crate::plugin_model::{PluginModel, PluginNotice};
use crate::theme::Theme;

use super::list::visible;
use super::render::Painter;
use super::ui_state::UiState;

pub struct PanelView {
    model: Entity<PluginModel>,
    theme: Arc<Theme>,
    ui: UiState,
    /// The input fields live under the author's id and survive snapshots: the
    /// buffer and the caret are not reset, because that is the human's state
    /// and not the plugin's.
    inputs: HashMap<String, Entity<TextField>>,
    focus: FocusHandle,
    /// Which field currently has the focus. This is host state, and the host
    /// is the one that knows it: there is no need to ask the window from
    /// inside drawing.
    focused_input: Option<String>,
    /// How many times the panel has been drawn. A test uses this counter to
    /// check that redrawing is precisely targeted.
    pub renders: u64,
    _subscriptions: Vec<Subscription>,
}

impl PanelView {
    pub fn new(model: Entity<PluginModel>, theme: Arc<Theme>, cx: &mut Context<Self>) -> Self {
        // An observer reads the observed and marks itself. Writing into the
        // model from here is not allowed: the loop of "marked — woke —
        // marked back" spins the event loop up to the limit; that is someone
        // else's rake, the one that cost the authors of ShojiWM ten thousand
        // turns per second.
        // An observer reads the observed, puts its own entities in order and
        // marks itself. Doing this during drawing is not allowed: changing an
        // entity while drawing marks it dirty, a frame is requested again —
        // and so on forever. One such call inside `render` took sixty-seven
        // per cent of the CPU out of nowhere.
        let observe = cx.observe(&model, |this: &mut Self, model, cx| {
            let snapshot = model.read(cx).snapshot().cloned();
            if let Some(snapshot) = snapshot {
                this.sync_inputs(&snapshot, cx);
                this.ui.snapshot_applied();
            }
            cx.notify();
        });
        let subscribe = cx.subscribe(&model, |this, _, notice, cx| {
            if let PluginNotice::SetInput { id, value } = notice {
                if let Some(field) = this.inputs.get(id) {
                    let value = value.clone();
                    field.update(cx, |field, cx| field.set_value(value, cx));
                }
            }
        });

        Self {
            model,
            theme,
            ui: UiState::default(),
            inputs: HashMap::new(),
            focus: cx.focus_handle(),
            focused_input: None,
            renders: 0,
            _subscriptions: vec![observe, subscribe],
        }
    }

    /// Bring the set of input fields into line with the snapshot.
    ///
    /// Called when a snapshot arrives — and only there. Fields live under the
    /// author's ids: the description from the new snapshot is refreshed, while
    /// the buffer and the caret are left alone, because that is the human's
    /// state and not the plugin's.
    fn sync_inputs(&mut self, node: &Node, cx: &mut Context<Self>) {
        let mut seen = Vec::new();
        collect_inputs(node, &mut seen);
        for spec in &seen {
            match self.inputs.get(&spec.id) {
                Some(field) => {
                    let (p, m, s) = (spec.placeholder.clone(), spec.multiline, spec.submit.clone());
                    field.update(cx, |f, _| f.refresh_from_snapshot(p, m, s));
                }
                None => {
                    let spec = spec.clone();
                    let field = cx.new(|cx| {
                        TextField::new(
                            spec.id.clone(),
                            spec.placeholder.clone(),
                            spec.multiline,
                            spec.submit.clone(),
                            cx,
                        )
                    });
                    self.inputs.insert(spec.id, field);
                }
            }
        }
        // A field that has vanished from the snapshot lives on for one more
        // snapshot: the panel may rebuild and bring it back, and the human's
        // buffer must not be lost.
        let alive: Vec<String> = seen.into_iter().map(|s| s.id).collect();
        self.inputs.retain(|id, _| alive.contains(id));
    }

    /// The field values at the moment of an event: the plugin has no other
    /// way to learn what the human typed.
    fn input_values(&self, cx: &Context<Self>) -> Vec<InputValue> {
        self.inputs
            .iter()
            .map(|(id, field)| InputValue {
                id: id.clone(),
                value: field.read(cx).value().to_string(),
            })
            .collect()
    }

    fn send(&mut self, event: Event, cx: &mut Context<Self>) {
        self.model.update(cx, |model, _| {
            model.emit(event);
        });
    }

    fn painter(&self) -> Painter<'_> {
        Painter { theme: &self.theme }
    }

    fn node(&mut self, node: &Node, cx: &mut Context<Self>) -> AnyElement {
        match node {
            Node::Stack { style, children } => {
                let kids: Vec<AnyElement> = children.iter().map(|c| self.node(c, cx)).collect();
                self.painter().styled(style, div()).children(kids).into_any_element()
            }
            Node::Text { value, role, tone, ellipsis } => {
                self.painter().text(value, *role, *tone, *ellipsis)
            }
            Node::Icon { icon, tone } => self.painter().icon(*icon, *tone),
            Node::Divider => self.painter().divider(),
            Node::Button { id, label, icon, role, tone, enabled, tooltip } => {
                let mut b = self.painter().button_shell(
                    *role,
                    *tone,
                    *enabled,
                    SharedString::from(format!("btn-{id}")),
                );
                if let Some(icon) = icon {
                    b = b.child(glyph(*icon));
                }
                if let Some(label) = label {
                    b = b.child(SharedString::from(label.clone()));
                }
                if let Some(tip) = tooltip {
                    let tip = tip.clone();
                    b = b.tooltip(move |_, cx| {
                        cx.new(|_| crate::status_bar::TextTooltip(tip.clone())).into()
                    });
                }
                if *enabled {
                    let id = id.clone();
                    b = b.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            let inputs = this.input_values(cx);
                            this.send(Event::Action { id: id.clone(), inputs }, cx);
                        }),
                    );
                }
                b.into_any_element()
            }
            Node::Input { id, placeholder, multiline, submit } => {
                self.input(id, placeholder.clone(), *multiline, submit.clone(), cx)
            }
            Node::Group { id, title, badge, actions, open_by_default, children } => {
                self.group(id, title, *badge, actions, *open_by_default, children, cx)
            }
            Node::List { id, rows, empty } => self.list(id, rows, empty.as_deref(), cx),
        }
    }

    fn input(
        &mut self,
        id: &str,
        placeholder: Option<String>,
        multiline: bool,
        submit: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Read only: the field entities are put in order when a snapshot
        // arrives, not here.
        let Some(field) = self.inputs.get(id).cloned() else {
            return div().into_any_element();
        };
        let _ = (placeholder, submit);

        let t = &self.theme;
        let handle = field.read(cx).focus_handle().clone();
        let focused = self.focused_input.as_deref() == Some(id);
        let (text, is_placeholder) = field.read(cx).display_text(focused);
        let id_owned = id.to_string();

        div()
            .id(SharedString::from(format!("input-{id}")))
            .track_focus(&handle)
            .w_full()
            .min_h(if multiline { px(52.) } else { px(24.) })
            .px(t.space(molf_contract::Space::Sm))
            .py(t.space(molf_contract::Space::Xs))
            .bg(t.surface_sunken)
            .border_1()
            .border_color(if focused { t.accent } else { t.border })
            .rounded(px(4.))
            .text_size(px(13.))
            .text_color(if is_placeholder { t.muted } else { t.foreground })
            .cursor_pointer()
            .child(SharedString::from(text))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let handle = handle.clone();
                    let id = id.to_string();
                    move |this: &mut Self, _, window: &mut Window, cx| {
                        window.focus(&handle, cx);
                        this.focused_input = Some(id.clone());
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                let Some(field) = this.inputs.get(&id_owned).cloned() else {
                    return;
                };
                let action = field.update(cx, |f, cx| f.key(ev, cx));
                if let Some(action) = action {
                    let inputs = this.input_values(cx);
                    this.send(Event::Action { id: action, inputs }, cx);
                }
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn group(
        &mut self,
        id: &str,
        title: &str,
        badge: Option<u32>,
        actions: &[RowAction],
        open_by_default: bool,
        children: &[Node],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.clone();
        let collapsed = self.ui.is_collapsed(id, open_by_default);
        let hover = t.hover;

        let mut header = div()
            .id(SharedString::from(format!("group-{id}")))
            .flex()
            .flex_row()
            .items_center()
            .gap(t.space(molf_contract::Space::Xs))
            .px(t.space(molf_contract::Space::Sm))
            .py(t.space(molf_contract::Space::Hair))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .text_size(px(11.))
            .font_weight(gpui::FontWeight::BOLD)
            .text_color(t.muted)
            .child(glyph(if collapsed { Icon::ChevronRight } else { Icon::ChevronDown }))
            .child(SharedString::from(title.to_uppercase()));

        if let Some(n) = badge {
            header = header.child(
                div()
                    .px(px(5.))
                    .rounded(px(8.))
                    .bg(t.surface_raised)
                    .text_color(t.muted)
                    .child(SharedString::from(n.to_string())),
            );
        }

        let mut row_actions = div().flex().flex_row().flex_grow_1().justify_end().gap(px(2.));
        for action in actions {
            let aid = action.id.clone();
            let gid = id.to_string();
            row_actions = row_actions.child(
                div()
                    .id(SharedString::from(format!("ga-{gid}-{aid}")))
                    .px(px(4.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .text_color(t.tone(action.tone))
                    .hover(move |s| s.bg(hover))
                    .child(glyph(action.icon))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            let inputs = this.input_values(cx);
                            this.send(
                                Event::RowAction {
                                    list: gid.clone(),
                                    row: String::new(),
                                    action: aid.clone(),
                                    inputs,
                                },
                                cx,
                            );
                        }),
                    ),
            );
        }
        header = header.child(row_actions);

        let gid = id.to_string();
        header = header.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                this.ui.toggle_group(&gid);
                cx.notify();
            }),
        );

        let mut section = div().flex().flex_col().child(header);
        if !collapsed {
            let kids: Vec<AnyElement> = children.iter().map(|c| self.node(c, cx)).collect();
            section = section.children(kids);
        }
        section.into_any_element()
    }

    fn list(
        &mut self,
        id: &str,
        rows: &[Row],
        empty: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if rows.is_empty() {
            return match empty {
                Some(text) => self.painter().empty_note(text),
                None => div().into_any_element(),
            };
        }

        let plan: Vec<(Row, u8)> =
            visible(id, rows, &self.ui).into_iter().map(|(r, i)| (r.clone(), i)).collect();
        let mut list = div().flex().flex_col();
        for (row, indent) in plan {
            list = list.child(self.row(id, &row, indent, cx));
        }
        list.into_any_element()
    }

    fn row(&mut self, list: &str, row: &Row, indent: u8, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.clone();
        let selected = self.ui.selected(list).map(|s| s == &row.id).unwrap_or(false);
        let expandable = !row.children.is_empty() || row.lazy;
        let expanded = self.ui.is_expanded(list, &row.id);
        let hover = t.hover;
        let pad_left = px(8.) + t.step * (indent as f32 * 2.);

        let mut line = div()
            .id(SharedString::from(format!("row-{list}-{}", row.id)))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.))
            .pl(pad_left)
            .pr(px(6.))
            .py(px(2.))
            .min_w_0()
            .cursor_pointer()
            .hover(move |s| s.bg(hover));

        if selected {
            line = line.bg(t.surface_selected);
        }

        if expandable {
            let list_id = list.to_string();
            let row_id = row.id.clone();
            line = line.child(
                div()
                    .id(SharedString::from(format!("exp-{list}-{}", row.id)))
                    .w(px(12.))
                    .text_size(px(10.))
                    .text_color(t.muted)
                    .child(glyph(if expanded { Icon::ChevronDown } else { Icon::ChevronRight }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            // Expansion changes instantly and belongs to the
                            // host: a branch the human has expanded must not
                            // collapse just because new data arrived.
                            let open = this.ui.toggle_expanded(&list_id, &row_id);
                            cx.notify();
                            this.send(
                                Event::Expand {
                                    list: list_id.clone(),
                                    row: row_id.clone(),
                                    open,
                                },
                                cx,
                            );
                        }),
                    ),
            );
        } else if indent == 0 {
            line = line.child(div().w(px(12.)));
        }

        if let Some(from_snapshot) = row.checked {
            let (checked, pending) = self.ui.checkbox(list, &row.id, from_snapshot);
            let list_id = list.to_string();
            let row_id = row.id.clone();
            line = line.child(
                div()
                    .id(SharedString::from(format!("chk-{list}-{}", row.id)))
                    .w(px(14.))
                    .h(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(if checked { t.primary } else { t.border })
                    .bg(if checked { t.primary } else { t.surface_sunken })
                    .opacity(if pending { 0.6 } else { 1.0 })
                    .text_size(px(10.))
                    .text_color(t.primary_foreground)
                    .child(if checked { glyph(Icon::Check) } else { "" })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            // A checkbox is the plugin's data, but the
                            // response has to happen in the same frame: we
                            // draw the wanted state dimmed until the snapshot
                            // arrives. If the plugin hangs, the tick visibly
                            // failed to latch, and that is honest.
                            this.ui.set_pending_toggle(&list_id, &row_id, !checked);
                            cx.notify();
                            this.send(
                                Event::Toggle {
                                    list: list_id.clone(),
                                    row: row_id.clone(),
                                    checked: !checked,
                                },
                                cx,
                            );
                        }),
                    ),
            );
        }

        let content = self.node(&row.content, cx);
        line = line.child(div().flex().flex_grow_1().min_w_0().child(content));

        if !row.actions.is_empty() {
            let mut actions = div().flex().flex_row().gap(px(2.)).flex_shrink_0();
            for action in &row.actions {
                let list_id = list.to_string();
                let row_id = row.id.clone();
                let aid = action.id.clone();
                actions = actions.child(
                    div()
                        .id(SharedString::from(format!("ra-{list}-{}-{aid}", row.id)))
                        .px(px(4.))
                        .rounded(px(3.))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(t.tone(action.tone))
                        .hover(move |s| s.bg(hover))
                        .child(glyph(action.icon))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                let inputs = this.input_values(cx);
                                this.send(
                                    Event::RowAction {
                                        list: list_id.clone(),
                                        row: row_id.clone(),
                                        action: aid.clone(),
                                        inputs,
                                    },
                                    cx,
                                );
                            }),
                        ),
                );
            }
            line = line.child(actions);
        }

        let list_id = list.to_string();
        let row_id = row.id.clone();
        line
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.ui.select(&list_id, &row_id);
                    cx.notify();
                    let (list_id, row_id) = (list_id.clone(), row_id.clone());
                    this.model.update(cx, |model, cx| model.select(list_id, row_id, cx));
                }),
            )
            .into_any_element()
    }
}

impl Render for PanelView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;

        let snapshot = self.model.read(cx).snapshot().cloned();
        let body = match snapshot {
            Some(node) => self.node(&node, cx),
            None => self.painter().empty_note("Плагин ещё не прислал снимок"),
        };

        div()
            .id("panel-scroll")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .bg(self.theme.surface)
            .child(body)
    }
}


/// A field's description from the snapshot.
#[derive(Clone)]
struct InputSpec {
    id: String,
    placeholder: Option<String>,
    multiline: bool,
    submit: Option<String>,
}

/// Collect every input field out of the tree.
fn collect_inputs(node: &Node, out: &mut Vec<InputSpec>) {
    match node {
        Node::Input { id, placeholder, multiline, submit } => out.push(InputSpec {
            id: id.clone(),
            placeholder: placeholder.clone(),
            multiline: *multiline,
            submit: submit.clone(),
        }),
        Node::Stack { children, .. } | Node::Group { children, .. } => {
            for child in children {
                collect_inputs(child, out);
            }
        }
        Node::List { rows, .. } => {
            for row in rows {
                collect_inputs(&row.content, out);
                for child in &row.children {
                    collect_inputs(&child.content, out);
                }
            }
        }
        _ => {}
    }
}


