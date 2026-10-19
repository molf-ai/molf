//! A Markdown file a terminal names, shown beside it (D449): a card at the
//! island's right edge, where the Changes panel goes, one per window while
//! open. The file is read on the session's host — where the program that
//! printed its path wrote it, a server a network away as often as not —
//! through its daemon (`ReadFile`), and drawn by the Markdown view the
//! chat's answers use.
//!
//! A link in it goes where a link in a terminal goes: an address to the
//! system's browser, another Markdown file — relative to this one — into
//! this panel. A link in the chat's answers too ([`follow_link`]).

use std::path::Path;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    text::TextView,
    v_flex,
};
use gpui_kit::{
    App, ClickEvent, Context, DragMoveEvent, EventEmitter, MouseButton, SharedString, Window, div, prelude::*, px,
};
use molf_proto::{Call, CallResult, FileFailure, FileText, READ_FILE_MAX, WirePath};

use crate::gui::{
    look,
    scale::rems_from_px,
    shell::{self, Shell, ShellEvent},
    table::{Key, wire},
};
use crate::t;

/// The panel's width at first, and the least and most a drag gives it: as
/// the Changes panel's (D436), a share of the island that leaves the
/// terminal beside it readable.
const WIDTH: f32 = 520.;
const MIN_WIDTH: f32 = 300.;
const MAX_SHARE: f32 = 0.75;
const ISLAND_SHARE: f32 = 0.6;
const NARROWEST: f32 = 240.;

/// A file to show, as its host read it.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    /// The session whose terminal named it: its host has the file, and a
    /// link in it is read there too.
    pub key: Key,
    /// Where it is on that host, absolute.
    pub path: WirePath,
    pub text: SharedString,
}

impl Preview {
    fn name(&self) -> String {
        self.path.as_path().file_name().map_or_else(|| self.path.display(), |name| name.to_string_lossy().into())
    }
}

impl Shell {
    /// Reads `path` — as a terminal of `key` shows it, or absolute — on
    /// that session's host, and shows it in the preview of the window the
    /// session's tab is in. What went wrong is said, unless `quiet`: a
    /// read again on the window's return that finds the file gone keeps
    /// what is shown rather than interrupt.
    pub(in crate::gui) fn preview_file(&mut self, key: Key, path: String, quiet: bool) {
        let call = Call::ReadFile { session: wire(key), path };
        self.request(key.host, call, move |shell, result, cx| match result {
            CallResult::File(FileText { path, text }) => {
                let window = shell.window_of_session(key).unwrap_or_else(|| shell.model().active_window());
                cx.emit(ShellEvent::Preview(window, Preview { key, path, text: text.into() }));
            }
            CallResult::FileRefused(failure) => {
                tracing::debug!(host = key.host, ?failure, "nothing to preview");
                if !quiet {
                    shell.inform(refusal(&failure), cx);
                }
            }
            CallResult::Error(error) if !quiet => shell.fail(key.host, &error, cx),
            _ => {}
        });
    }
}

/// Why a file is not shown, in words.
fn refusal(failure: &FileFailure) -> String {
    let path = failure.path().display();
    let path = path.as_str();
    match failure {
        FileFailure::NotFound { .. } => t!("preview-not-found", path = path),
        FileFailure::NotAFile { .. } => t!("preview-not-a-file", path = path),
        FileFailure::TooLarge { size, .. } => {
            tracing::debug!(size, limit = READ_FILE_MAX, "too large to preview");
            t!("preview-too-large", path = path)
        }
        FileFailure::NotText { .. } => t!("preview-not-text", path = path),
        FileFailure::Unreadable { said, .. } => t!("preview-unreadable", path = path, detail = said.as_str()),
    }
}

/// Whether a click on a link is one that follows it: the left button or
/// the middle one, as GPUI's own link does; a right click is the menu's.
pub(in crate::gui) fn follows(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(click) => matches!(click.up.button, MouseButton::Left | MouseButton::Middle),
        _ => true,
    }
}

/// Where a link in Markdown that `key`'s host gave goes (D449): an address
/// a terminal would open, to the system; a Markdown file into the preview —
/// relative to `dir`, the folder of the file it is in, or with none, to the
/// session's folder, as a chat's answer means it. Anything else nowhere: an
/// agent's answer may hold any address, and the system starts whatever is
/// registered for a scheme.
pub(in crate::gui) fn follow_link(key: Key, dir: Option<&Path>, url: &str, cx: &mut App) {
    if molf_client::links::may_open(url, molf_platform::system::hostname()) {
        if shell::shell(cx).read(cx).opens_here(key.host, url) {
            cx.open_url(url);
        }
        return;
    }
    let file = url.split(['#', '?']).next().unwrap_or(url);
    if file.contains("://") || !molf_client::links::is_markdown(file) {
        return;
    }
    let path = match dir {
        Some(dir) if !file.starts_with('/') && !file.starts_with('~') => dir.join(file).to_string_lossy().into_owned(),
        _ => file.to_string(),
    };
    shell::later(cx, move |shell, _| shell.preview_file(key, path, false));
}

/// The panel asks its window to close it.
pub enum PreviewEvent {
    Close,
}

/// The panel's left edge, being dragged.
#[derive(Clone, Copy)]
struct Edge;

struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub struct PreviewPanel {
    shown: Preview,
    /// Counts the files shown: another file starts at its top, the same
    /// one read again stays where it was scrolled to.
    file: usize,
    /// In window pixels: the drag that sets it is in them.
    width: f32,
}

impl EventEmitter<PreviewEvent> for PreviewPanel {}

impl PreviewPanel {
    pub fn new(shown: Preview) -> Self {
        Self { shown, file: 0, width: WIDTH }
    }

    /// Another file, or the same one read again.
    pub fn show(&mut self, shown: Preview, cx: &mut Context<Self>) {
        if self.shown != shown {
            if self.shown.path != shown.path || self.shown.key != shown.key {
                self.file += 1;
            }
            self.shown = shown;
            cx.notify();
        }
    }

    #[cfg(test)]
    pub fn shown(&self) -> &Preview {
        &self.shown
    }

    /// Reads the file again; `quiet` keeps a failure to itself.
    pub fn reload(&self, quiet: bool, cx: &mut App) {
        let (key, path) = (self.shown.key, self.shown.path.display());
        shell::later(cx, move |shell, _| shell.preview_file(key, path, quiet));
    }

    /// As tall as the island's tab bars, so the panel's top lines up with
    /// the terminal's: the file's name, the folder it is in under it on
    /// hover, Reload and Close.
    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let name = SharedString::from(self.shown.name());
        let full = SharedString::from(self.shown.path.display());
        h_flex()
            .flex_none()
            .h(rems_from_px(look::TAB_BAR_HEIGHT))
            .px(rems_from_px(12.))
            .gap_2()
            .child(Icon::new(IconName::FileText).size_3p5().text_color(muted))
            .child(
                div()
                    .id("preview-title")
                    .debug_selector(|| "preview-title".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(rems_from_px(look::TEXT_LABEL))
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
                    })
                    .child(name),
            )
            .child(
                Button::new("preview-reload")
                    .debug_selector(|| "preview-reload".into())
                    .icon(IconName::RefreshCw)
                    .ghost()
                    .xsmall()
                    .accessibility_label(t!("preview-reload"))
                    .tooltip(t!("preview-reload"))
                    .on_click(cx.listener(|this, _, _, cx| this.reload(false, cx))),
            )
            .child(
                Button::new("preview-close")
                    .debug_selector(|| "preview-close".into())
                    .icon(IconName::Close)
                    .ghost()
                    .xsmall()
                    .accessibility_label(t!("preview-close"))
                    .tooltip(t!("preview-close"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Close))),
            )
    }
}

impl Render for PreviewPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chrome = look::Chrome::of(cx.theme());
        let key = self.shown.key;
        let dir = self.shown.path.as_path().parent().map(Path::to_path_buf);
        let text = TextView::markdown("preview-markdown", self.shown.text.clone()).selectable(true).on_link_click(
            move |url, event, _, cx| {
                if follows(event) {
                    follow_link(key, dir.as_deref(), url, cx);
                }
            },
        );
        let edge = div()
            .id("preview-edge")
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(look::SPLIT_GRAB))
            .cursor_col_resize()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_drag(Edge, |_, _, _, cx| cx.new(|_| Nothing));
        v_flex()
            .id("preview")
            .debug_selector(|| "preview-panel".into())
            .relative()
            .flex_none()
            .w(px(self.width))
            .max_w(gpui_kit::relative(ISLAND_SHARE))
            .min_w(px(NARROWEST))
            .h_full()
            .border_l_1()
            .border_color(chrome.edge)
            .overflow_hidden()
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Edge>, window, cx| {
                let wanted = f32::from(event.bounds.right() - event.event.position.x);
                let most = f32::from(window.viewport_size().width) * MAX_SHARE;
                this.width = wanted.clamp(MIN_WIDTH, most.max(MIN_WIDTH));
                cx.notify();
            }))
            .child(self.title_bar(cx))
            .child(
                div()
                    .id(("preview-body", self.file))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(rems_from_px(16.))
                    .py(rems_from_px(12.))
                    .child(text),
            )
            .child(edge)
    }
}
