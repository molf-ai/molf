//! "Change icon…" on a folder's head (S12, D290): a project's mark — any
//! Lucide icon of the catalogue, searched by name, in one of ten colours.
//! A colour is chosen first and the icons show in it; a click on an icon
//! writes both and closes. A repository the list found by itself becomes a
//! project with that mark.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Role, SharedString,
    Styled as _, Subscription, Window, div, prelude::*,
};

use crate::gui::{
    control::control_with_id,
    look,
    scale::{rems_from_px, scaled_px},
    shell::{
        self,
        projects::{COLORS, ListFolder},
    },
};
use crate::t;

/// Icons shown at once: the catalogue has nearly two thousand, and a search
/// narrows them faster than a scroll.
const SHOWN: usize = 96;

struct LookPicker {
    folder: ListFolder,
    search: Entity<InputState>,
    color: u32,
    /// Every icon of the catalogue, by its name.
    names: Rc<Vec<String>>,
    _subscription: Subscription,
}

/// Every Lucide icon the window can draw, by name, sorted.
fn catalogue() -> Vec<String> {
    let mut names: Vec<String> = gpui_kit::assets::AllAssets::iter()
        .filter_map(|path| path.strip_prefix("icons/")?.strip_suffix(".svg").map(str::to_string))
        .filter(|name| !name.contains('/'))
        .collect();
    names.sort();
    names
}

pub fn open(folder: ListFolder, window: &mut Window, cx: &mut App) {
    let title = t!("look-picker-title", project = folder.name.as_str());
    let view = cx.new(|cx| {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("look-picker-search")));
        let subscription = cx.subscribe(&search, |_: &mut LookPicker, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        LookPicker { color: folder.color, folder, search, names: Rc::new(catalogue()), _subscription: subscription }
    });
    let focus = view.read(cx).search.read(cx).focus_handle(cx);
    window.open_dialog(cx, move |dialog, window, _| {
        let view = view.clone();
        dialog
            .title(SharedString::from(title.clone()))
            .w(scaled_px(460., window))
            .content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

impl LookPicker {
    /// The mark written — `icon` in the colour chosen — and the dialog gone.
    fn choose(&mut self, icon: String, window: &mut Window, cx: &mut Context<Self>) {
        let (folder, color) = (self.folder.clone(), self.color);
        shell::later(cx, move |shell, cx| shell.set_look(&folder, &icon, color, cx));
        window.close_dialog(cx);
    }
}

impl Render for LookPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let hover = theme.foreground.opacity(look::HOVER_ALPHA);
        let (border, muted) = (theme.border, theme.muted_foreground);
        let query = self.search.read(cx).value().trim().to_lowercase();
        let tint = super::project::color(self.color);
        let swatches = COLORS.iter().map(|&rgb| {
            let chosen = rgb == self.color;
            let label = format!("#{rgb:06x}");
            control_with_id(SharedString::from(format!("look-color-{label}")), Role::Button, label.clone())
                .debug_selector(move || format!("look-color-{label}"))
                .size(rems_from_px(20.))
                .rounded_full()
                .bg(super::project::color(rgb))
                .cursor_pointer()
                .when(chosen, |s| s.border_2().border_color(theme.foreground))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.color = rgb;
                    cx.notify();
                }))
        });
        let names = self.names.clone();
        let matching: Vec<&String> =
            names.iter().filter(|name| query.is_empty() || name.contains(query.as_str())).take(SHOWN).collect();
        let current = self.folder.icon.clone();
        let icons = matching.into_iter().map(|name| {
            let name = name.clone();
            let chosen = name == current;
            control_with_id(SharedString::from(format!("look-icon-{name}")), Role::Button, name.clone())
                .debug_selector({
                    let name = name.clone();
                    move || format!("look-icon-{name}")
                })
                .size(rems_from_px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(rems_from_px(look::HOVER_RADIUS))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .when(chosen, |s| s.border_1().border_color(border))
                .child(Icon::default().path(format!("icons/{name}.svg")).size(rems_from_px(16.)).text_color(tint))
                .on_click(cx.listener(move |this, _, window, cx| this.choose(name.clone(), window, cx)))
        });
        let keep = self.folder.icon.clone();
        v_flex()
            .gap_3()
            .child(h_flex().gap_2().children(swatches))
            .child(div().debug_selector(|| "look-search".into()).child(Input::new(&self.search)))
            .child(
                div()
                    .id("look-icons")
                    .max_h(rems_from_px(260.))
                    .overflow_y_scroll()
                    .child(div().flex().flex_wrap().gap_1().children(icons)),
            )
            .child(div().text_xs().text_color(muted).child(t!("look-picker-about")))
            .child(
                h_flex().justify_end().child(
                    div().debug_selector(|| "look-done".into()).child(
                        Button::new("look-done")
                            .label(t!("look-picker-done"))
                            .primary()
                            .on_click(cx.listener(move |this, _, window, cx| this.choose(keep.clone(), window, cx))),
                    ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_catalogue_has_the_marks_the_list_uses() {
        let names = super::catalogue();
        assert!(names.len() > 1000, "the whole of Lucide, not the default bundle: {}", names.len());
        for name in [crate::gui::shell::projects::DEFAULT_ICON, crate::gui::shell::projects::OTHER_ICON, "sparkles"] {
            assert!(names.iter().any(|n| n == name), "{name}");
        }
    }
}
