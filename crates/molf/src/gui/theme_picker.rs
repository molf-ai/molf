//! Theme selection (C12, D438): the palette's list and fuzzy search, with
//! a reversible preview. Only confirmation reaches the settings writer.

use gpui_kit::base::actions::Cancel;
use gpui_kit::component::{
    ActiveTheme as _, Theme, ThemeMode, ThemeRegistry, WindowExt as _,
    command::{Command, CommandItem, CommandState},
    h_flex,
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Global, SharedString,
    WeakEntity, Window, div, prelude::*,
};

use super::{
    palette::{Needle, fuzzy_score, haystack},
    scale::{rems_from_px, scaled_px},
    shell, themes,
};
use crate::t;

struct Picker {
    search: Entity<CommandState>,
    focus: FocusHandle,
    original: Option<Theme>,
    current: SharedString,
    previewed: SharedString,
    rows: Vec<(SharedString, ThemeMode, Vec<char>)>,
    visible: Vec<usize>,
    query: SharedString,
}

#[derive(Clone)]
struct ActivePicker {
    view: WeakEntity<Picker>,
    window: AnyWindowHandle,
}

impl Global for ActivePicker {}

pub fn open(window: &mut Window, cx: &mut App) {
    // There is only one global theme: overlapping previews must never take
    // snapshots of one another. Reopening here just returns to its search.
    if let Some(active) = cx.try_global::<ActivePicker>().cloned()
        && let Some(view) = active.view.upgrade()
        && view.read(cx).original.is_some()
    {
        if active.window == window.window_handle() {
            window.focus(&view.read(cx).search.focus_handle(cx), cx);
            return;
        }
        view.update(cx, |this, cx| this.restore(cx));
        let _ = active.window.update(cx, |_, window, cx| window.close_dialog(cx));
    }
    let original = Theme::global(cx).clone();
    let current = original.theme_name().clone();
    let mut rows: Vec<_> = themes::available(cx)
        .into_iter()
        .map(|(name, mode)| {
            let hay = haystack(&name);
            (name, mode, hay)
        })
        .collect();
    // The initial highlight names what is already on screen, without a
    // deferred scroll or a preview merely from opening the picker.
    rows.sort_by_key(|(name, _, _)| *name != current);
    let search = cx.new(|cx| CommandState::new(window, cx));
    let view = cx.new(|cx| {
        let focus = cx.focus_handle();
        cx.on_focus_out(&focus, window, |this: &mut Picker, _, window, cx| this.dismiss(window, cx)).detach();
        cx.observe_window_activation(window, |this: &mut Picker, window, cx| {
            if !window.is_window_active() {
                this.dismiss(window, cx);
            }
        })
        .detach();
        // Direct close_dialog and window destruction do not call a dialog's
        // button callbacks. Entity release covers both as well.
        cx.on_release(|this: &mut Picker, cx| this.restore(cx)).detach();
        Picker {
            search: search.clone(),
            focus,
            original: Some(original),
            previewed: current.clone(),
            current,
            visible: (0..rows.len()).collect(),
            rows,
            query: SharedString::default(),
        }
    });
    cx.set_global(ActivePicker { view: view.downgrade(), window: window.window_handle() });
    window.open_dialog(cx, move |dialog, window, _| {
        let content = view.clone();
        let owner = view.downgrade();
        dialog
            .w(scaled_px(660., window))
            .p_0()
            .close_button(false)
            .on_close(move |_, _, cx| {
                let _ = owner.update(cx, |this, cx| this.restore(cx));
            })
            .content(move |content_view, _, _| content_view.child(content.clone()))
    });
    window.defer(cx, move |window, cx| window.focus(&search.focus_handle(cx), cx));
}

/// Publish already resolved colors without reloading the mode's config or
/// resolving fonts. Theme::update still synchronizes Kit's Base layer and
/// refreshes every window; a bare global assignment would leave Base stale.
fn install(theme: Theme, cx: &mut App) {
    *Theme::global_mut(cx) = theme;
    Theme::update(cx, |_| {});
    shell::shell(cx).update(cx, |shell, cx| shell.refresh_theme(cx));
}

impl Picker {
    fn restore(&mut self, cx: &mut App) {
        if let Some(original) = self.original.take() {
            install(original, cx);
        }
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.original.is_some() {
            self.restore(cx);
            window.close_dialog(cx);
        }
    }

    fn preview(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(original) = &self.original else { return };
        let Some(&(ref name, _, _)) = self.visible.get(index).map(|&index| &self.rows[index]) else { return };
        if self.previewed == *name {
            return;
        }
        let Some(config) = ThemeRegistry::global(cx).themes().get(name).cloned() else { return };
        let mut resolved = original.clone();
        resolved.apply_config(&config);
        // Theme files can carry typography and radii. Navigation changes
        // colors only, so the picker and terminals never change geometry.
        let mut preview = original.clone();
        preview.colors = resolved.colors;
        preview.tokens = resolved.tokens;
        preview.highlight_theme = resolved.highlight_theme;
        preview.light_theme = resolved.light_theme;
        preview.dark_theme = resolved.dark_theme;
        preview.mode = resolved.mode;
        self.previewed = name.clone();
        install(preview, cx);
    }

    fn filter(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_owned().into();
        let needle = Needle::new(query);
        let mut matches: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, (_, _, hay))| fuzzy_score(&needle, hay).map(|score| (index, score)))
            .collect();
        matches.sort_by_key(|(_, score)| *score);
        self.visible = matches.into_iter().map(|(index, _)| index).collect();
        self.preview(0, cx);
        cx.notify();
    }

    fn confirm(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.original.is_none() {
            return;
        }
        let Some(&index) = self.visible.get(index) else { return };
        let name = self.rows[index].0.clone();
        self.original = None;
        shell::shell(cx).update(cx, |shell, cx| shell.select_theme(&name, cx));
        window.close_dialog(cx);
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items: Vec<_> = self
            .visible
            .iter()
            .map(|&index| {
                let (name, mode, _) = &self.rows[index];
                let name = name.clone();
                let current = name == self.current;
                let mode = if mode.is_dark() { t!("settings-mode-dark") } else { t!("settings-mode-light") };
                CommandItem::new().label(name.clone()).child(move |_, cx| {
                    let selector = name.clone();
                    h_flex()
                        .debug_selector(move || format!("theme-picker-row-{selector}"))
                        .w_full()
                        .h(rems_from_px(28.))
                        .gap_3()
                        .child(div().flex_1().child(name.clone()))
                        .when(current, |row| {
                            row.child(
                                div()
                                    .debug_selector(|| "theme-picker-current".to_owned())
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t!("theme-picker-current")),
                            )
                        })
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(mode.clone()))
                })
            })
            .collect();
        let select = cx.weak_entity();
        let query = cx.weak_entity();
        let confirm = cx.weak_entity();
        div()
            .id("theme-picker")
            .debug_selector(|| "theme-picker".to_owned())
            .track_focus(&self.focus)
            .key_context("CommandPalette")
            // Command normally clears a nonempty query on Escape. A preview
            // must instead roll back and close on the very first Escape.
            .capture_action(cx.listener(|this, _: &Cancel, window, cx| {
                cx.stop_propagation();
                this.dismiss(window, cx);
            }))
            .child(
                Command::new(&self.search)
                    .bordered(false)
                    .filterable(false)
                    .placeholder(t!("theme-picker-placeholder"))
                    .max_h(rems_from_px(420.))
                    .items(items)
                    .empty(|_, _, _| div().p_4().child(t!("theme-picker-empty")))
                    .on_query(move |text, _, cx| {
                        let _ = query.update(cx, |this, cx| this.filter(text, cx));
                    })
                    .on_select(move |index, _, cx| {
                        let _ = select.update(cx, |this, cx| {
                            // Command resets the old model's selection before
                            // delivering on_query. Only the new matches may
                            // preview that reset; filter() handles them.
                            if this.search.read(cx).query(cx) == this.query {
                                this.preview(index.row, cx);
                            }
                        });
                    })
                    .on_confirm(move |index, window, cx| {
                        let _ = confirm.update(cx, |this, cx| this.confirm(index.row, window, cx));
                    }),
            )
    }
}
