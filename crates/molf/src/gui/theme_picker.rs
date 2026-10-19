//! Theme selection (C12, D438): the palette's list and fuzzy search, with
//! a reversible preview. Only confirmation reaches the settings writer.
//! A row of Settings opens it on one slot (D442): that mode's themes only,
//! and Enter writes that slot alone.

use gpui_kit::base::actions::Cancel;
use gpui_kit::component::{
    ActiveTheme as _, Theme, ThemeMode, ThemeRegistry, WindowExt as _,
    command::{Command, CommandItem, CommandState},
    h_flex,
};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Global, Pixels, Point,
    ScrollWheelEvent, SharedString, WeakEntity, Window, component::IndexPath, div, prelude::*,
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
    /// The light or the dark slot, when a row of Settings opened the picker
    /// (D442); `None` lists every theme and Enter writes the mode with it.
    slot: Option<ThemeMode>,
    current: SharedString,
    previewed: SharedString,
    rows: Vec<(SharedString, ThemeMode, Vec<char>)>,
    visible: Vec<usize>,
    query: SharedString,
    /// Where the pointer was as the picker opened, until it moves, a scroll
    /// comes or a key is pressed (D442).
    resting: Option<Point<Pixels>>,
}

#[derive(Clone)]
struct ActivePicker {
    view: WeakEntity<Picker>,
    window: AnyWindowHandle,
}

impl Global for ActivePicker {}

/// Every theme: the palette's "Select Theme…" and its chord.
pub fn open(window: &mut Window, cx: &mut App) {
    open_on(None, window, cx);
}

/// The themes of one mode, from that mode's row in Settings (D442): Enter
/// writes that slot and leaves the mode as the person set it.
pub fn open_slot(mode: ThemeMode, window: &mut Window, cx: &mut App) {
    open_on(Some(mode), window, cx);
}

fn open_on(slot: Option<ThemeMode>, window: &mut Window, cx: &mut App) {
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
    let on_screen = original.theme_name().clone();
    // A slot's own theme, which is not on screen while the other mode is.
    let current = match slot {
        None => on_screen.clone(),
        Some(ThemeMode::Dark) => original.dark_theme.name.clone(),
        Some(ThemeMode::Light) => original.light_theme.name.clone(),
    };
    let mut rows: Vec<_> = themes::available(cx)
        .into_iter()
        .filter(|(_, mode)| slot.is_none_or(|slot| *mode == slot))
        .map(|(name, mode)| {
            let hay = haystack(&name);
            (name, mode, hay)
        })
        .collect();
    // The initial highlight names the current theme, without a deferred
    // scroll; opening the whole list previews nothing, it is on screen.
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
            slot,
            previewed: on_screen,
            current,
            visible: (0..rows.len()).collect(),
            rows,
            query: SharedString::default(),
            resting: Some(window.mouse_position()),
        }
    });
    cx.set_global(ActivePicker { view: view.downgrade(), window: window.window_handle() });
    // The dark row opened in a light window: the highlighted theme is shown
    // at once, as every highlight is.
    if slot.is_some() {
        view.update(cx, |this, cx| this.preview(0, cx));
    }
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
    publish(theme, cx);
    shell::shell(cx).update(cx, |shell, cx| shell.refresh_theme(cx));
}

fn publish(theme: Theme, cx: &mut App) {
    *Theme::global_mut(cx) = theme;
    Theme::update(cx, |_| {});
}

/// `name`'s colours over `base`. Theme files can carry typography and
/// radii; navigation changes colors only, so the picker and terminals never
/// change geometry.
fn colored(base: &Theme, name: &SharedString, cx: &App) -> Option<Theme> {
    let config = ThemeRegistry::global(cx).themes().get(name).cloned()?;
    let mut resolved = base.clone();
    resolved.apply_config(&config);
    let mut preview = base.clone();
    preview.colors = resolved.colors;
    preview.tokens = resolved.tokens;
    preview.highlight_theme = resolved.highlight_theme;
    preview.light_theme = resolved.light_theme;
    preview.dark_theme = resolved.dark_theme;
    preview.mode = resolved.mode;
    Some(preview)
}

/// The shell applied the settings' theme while a preview is open (D442):
/// every write of `settings.json`, of any key, and every reload of it apply
/// the whole appearance again, which put the settings' colours back under
/// the person's arrows. What the settings say now becomes what Escape
/// returns to, and the preview goes back on screen over it; the shell
/// repaints the terminals afterwards. Called inside the shell's update, so
/// it must not touch the shell.
pub(super) fn keep_preview(cx: &mut App) {
    let Some(view) = cx.try_global::<ActivePicker>().and_then(|active| active.view.upgrade()) else { return };
    view.update(cx, |this, cx| this.rebase(cx));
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
        let Some(preview) = colored(original, name, cx) else { return };
        self.previewed = name.clone();
        install(preview, cx);
    }

    /// A highlight that came by itself: the list opened under a pointer that
    /// has not moved — a click on a Settings row leaves it right there — and
    /// GPUI hovers the row that appeared beneath it (D442). Previewing that
    /// row showed a theme nobody pointed at, and the arrows started from it.
    /// A key, a move of the pointer or a scroll ends this; hover counts from
    /// then on.
    fn under_resting_pointer(&mut self, window: &Window) -> bool {
        if window.last_input_was_keyboard() || self.resting != Some(window.mouse_position()) {
            self.resting = None;
        }
        self.resting.is_some()
    }

    /// The highlight back on the theme on screen.
    fn keep_highlight(&self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.visible.iter().position(|&index| self.rows[index].0 == self.previewed);
        self.search.update(cx, |state, cx| state.set_selected_index(shown.map(IndexPath::new), window, cx));
    }

    fn rebase(&mut self, cx: &mut Context<Self>) {
        if self.original.is_none() {
            return;
        }
        let original = Theme::global(cx).clone();
        let preview =
            if self.previewed == *original.theme_name() { None } else { colored(&original, &self.previewed, cx) };
        self.original = Some(original);
        if let Some(preview) = preview {
            publish(preview, cx);
        }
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
        let slot = self.slot;
        shell::shell(cx).update(cx, |shell, cx| match slot {
            None => shell.select_theme(&name, cx),
            Some(mode) => shell.set_theme(mode, &name, cx),
        });
        window.close_dialog(cx);
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // One slot's list is all of one mode: no word for it on each row.
        let modes = self.slot.is_none();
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
                        .when(modes, |row| {
                            row.child(div().text_xs().text_color(cx.theme().muted_foreground).child(mode.clone()))
                        })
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
            // A two-finger scroll leaves the pointer where it rests, and GPUI
            // hovers each row the list slides under it. Still resting, every
            // one put the highlight back on the shown theme, and the
            // highlight scrolled the list back to the top.
            .on_scroll_wheel(cx.listener(|this, _: &ScrollWheelEvent, _, _| this.resting = None))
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
                    .on_select(move |index, window, cx| {
                        let _ = select.update(cx, |this, cx| {
                            // Command resets the old model's selection before
                            // delivering on_query. Only the new matches may
                            // preview that reset; filter() handles them.
                            if this.search.read(cx).query(cx) != this.query {
                                return;
                            }
                            if this.under_resting_pointer(window) {
                                this.keep_highlight(window, cx);
                                return;
                            }
                            this.preview(index.row, cx);
                        });
                    })
                    .on_confirm(move |index, window, cx| {
                        let _ = confirm.update(cx, |this, cx| this.confirm(index.row, window, cx));
                    }),
            )
    }
}
