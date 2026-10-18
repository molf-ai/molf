//! "Change icon…" on a folder's head (S12, D290): a project's mark — any
//! Lucide icon of the catalogue, searched by name, in one of ten colours, or
//! an image: a website's favicon by its domain, an image by its address
//! (D393). A colour is chosen first and the icons show in it; a click on an
//! icon writes both and closes, Enter in an image's field — or Done — writes
//! the image. A repository the list found by itself becomes a project with
//! that mark.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Role, SharedString,
    Styled as _, Subscription, Window, div, prelude::*,
};
use molf_core::projects::{Mark, domain_of, https};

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
    /// A website whose favicon marks the project, and an image's address.
    favicon: Entity<InputState>,
    url: Entity<InputState>,
    /// Why what was typed there is not taken.
    refused: Option<String>,
    color: u32,
    /// Every icon of the catalogue, by its name.
    names: Rc<Vec<String>>,
    _subscriptions: Vec<Subscription>,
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

/// The mark the image fields make: the favicon's when its field says
/// something, else the address's; `Ok(None)` when both are empty, `Err` with
/// the reason when what is typed is not one.
fn typed_mark(favicon: &str, url: &str) -> Result<Option<Mark>, String> {
    let (favicon, url) = (favicon.trim(), url.trim());
    if !favicon.is_empty() {
        return domain_of(favicon)
            .map(|domain| Some(Mark::Favicon(domain)))
            .ok_or_else(|| t!("look-picker-favicon-bad"));
    }
    if !url.is_empty() {
        return https(url).map(|url| Some(Mark::Url(url.to_string()))).ok_or_else(|| t!("look-picker-url-bad"));
    }
    Ok(None)
}

pub fn open(folder: ListFolder, window: &mut Window, cx: &mut App) {
    let title = t!("look-picker-title", project = folder.name.as_str());
    let view = cx.new(|cx| {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("look-picker-search")));
        // The image it has now, in the field it came from.
        let (domain, address) = match Mark::parse(&folder.icon) {
            Some(Mark::Favicon(domain)) => (domain, String::new()),
            Some(Mark::Url(url)) => (String::new(), url),
            _ => (String::new(), String::new()),
        };
        let field = |placeholder: String, value: String, window: &mut Window, cx: &mut Context<LookPicker>| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(placeholder);
                state.set_value(value, window, cx);
                state
            })
        };
        let favicon = field(t!("look-picker-favicon-placeholder"), domain, window, cx);
        let url = field(t!("look-picker-url-placeholder"), address, window, cx);
        let mut subscriptions = vec![cx.subscribe(&search, |_: &mut LookPicker, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        })];
        // Enter is the dialog's: it reaches `on_ok` below from every field.
        for image in [&favicon, &url] {
            subscriptions.push(cx.subscribe(image, |this: &mut LookPicker, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event
                    && this.refused.take().is_some()
                {
                    cx.notify();
                }
            }));
        }
        LookPicker {
            color: folder.color,
            folder,
            search,
            favicon,
            url,
            refused: None,
            names: Rc::new(catalogue()),
            _subscriptions: subscriptions,
        }
    });
    let focus = view.read(cx).search.read(cx).focus_handle(cx);
    window.open_dialog(cx, move |dialog, window, _| {
        let (view, ok) = (view.clone(), view.clone());
        dialog
            .title(SharedString::from(title.clone()))
            .w(scaled_px(460., window))
            .content(move |content, _, _| content.child(view.clone()))
            .on_ok(move |_, window, cx| ok.update(cx, |this, cx| this.confirm(window, cx)))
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

    /// Enter or Done: the image typed, else the icon it has, in the colour
    /// chosen — and whether the dialog may go. What is not an image stays
    /// in it with the reason.
    fn confirm(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let favicon = self.favicon.read(cx).value().to_string();
        let url = self.url.read(cx).value().to_string();
        let icon = match typed_mark(&favicon, &url) {
            Ok(Some(mark)) => mark.setting(),
            Ok(None) => self.folder.icon.clone(),
            Err(reason) => {
                self.refused = Some(reason);
                cx.notify();
                return false;
            }
        };
        let (folder, color) = (self.folder.clone(), self.color);
        shell::later(cx, move |shell, cx| shell.set_look(&folder, &icon, color, cx));
        true
    }

    fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm(window, cx) {
            window.close_dialog(cx);
        }
    }
}

impl Render for LookPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let hover = theme.foreground.opacity(look::HOVER_ALPHA);
        let (border, muted, danger) = (theme.border, theme.muted_foreground, theme.danger);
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
        // An image instead of an icon (D393): a label and its field a row.
        let field = |label: String, selector: &'static str, input: &Entity<InputState>| {
            h_flex()
                .gap_2()
                .child(div().w(rems_from_px(110.)).flex_none().text_xs().text_color(muted).child(label))
                .child(
                    div().flex_1().min_w_0().debug_selector(move || selector.into()).child(Input::new(input).small()),
                )
        };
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
            .child(
                v_flex()
                    .gap_2()
                    .child(field(t!("look-picker-favicon"), "look-favicon", &self.favicon))
                    .child(field(t!("look-picker-url"), "look-url", &self.url))
                    .children(self.refused.clone().map(|reason| {
                        div()
                            .debug_selector(|| "look-image-refused".into())
                            .text_xs()
                            .text_color(danger)
                            .child(SharedString::from(reason))
                    })),
            )
            .child(div().text_xs().text_color(muted).child(t!("look-picker-about")))
            .child(
                h_flex().justify_end().child(
                    div().debug_selector(|| "look-done".into()).child(
                        Button::new("look-done")
                            .label(t!("look-picker-done"))
                            .primary()
                            .on_click(cx.listener(move |this, _, window, cx| this.done(window, cx))),
                    ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_has_the_marks_the_list_uses() {
        let names = super::catalogue();
        assert!(names.len() > 1000, "the whole of Lucide, not the default bundle: {}", names.len());
        for name in [crate::gui::shell::projects::DEFAULT_ICON, crate::gui::shell::projects::OTHER_ICON, "sparkles"] {
            assert!(names.iter().any(|n| n == name), "{name}");
        }
    }

    /// D393: a domain or an address typed becomes the mark; the favicon's
    /// field first; what is neither is refused with its reason.
    #[test]
    fn an_image_typed_becomes_the_mark() {
        assert_eq!(typed_mark(" https://GoloveAI.com/ ", ""), Ok(Some(Mark::Favicon("goloveai.com".into()))));
        assert_eq!(typed_mark("", "https://x.dev/a.png"), Ok(Some(Mark::Url("https://x.dev/a.png".into()))));
        assert_eq!(typed_mark("a.dev", "https://x.dev/a.png"), Ok(Some(Mark::Favicon("a.dev".into()))));
        assert_eq!(typed_mark(" ", ""), Ok(None));
        assert_eq!(typed_mark("not a domain", ""), Err(t!("look-picker-favicon-bad")));
        assert_eq!(typed_mark("", "http://x.dev/a.png"), Err(t!("look-picker-url-bad")));
    }
}
