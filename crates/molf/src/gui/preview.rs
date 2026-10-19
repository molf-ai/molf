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
//!
//! The daemon reads each file on a thread of its own, so answers pass one
//! another, and one may come after the person moved on. A file asked for
//! is shown only while nothing was asked of that window's preview since
//! ([`Asked`]); a file read again goes to the panel that asked, only while
//! it still shows that file, and never opens one.

use std::{collections::HashMap, path::Path};

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    text::TextView,
    v_flex,
};
use gpui_kit::{App, ClickEvent, Context, EventEmitter, MouseButton, SharedString, Window, div, prelude::*, px};
use molf_layout::WindowId;
use molf_proto::{Call, CallResult, FileFailure, FileText, READ_FILE_MAX, WirePath};

use crate::gui::{
    look,
    scale::rems_from_px,
    shell::{self, Shell, ShellEvent},
    table::{Key, wire},
    window::side,
};
use crate::t;

/// The panel's width at first; a drag changes it (`window::side`).
const WIDTH: f32 = 520.;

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

/// What each window's preview was last asked to show: a number per ask,
/// the latest one kept per window, and forgotten when its panel closes.
#[derive(Default)]
pub(in crate::gui) struct Asked {
    last: u64,
    by_window: HashMap<WindowId, u64>,
}

impl Asked {
    fn ask(&mut self, window: WindowId) -> u64 {
        self.last += 1;
        self.by_window.insert(window, self.last);
        self.last
    }

    fn is_latest(&self, window: WindowId, asked: u64) -> bool {
        self.by_window.get(&window) == Some(&asked)
    }
}

impl Shell {
    /// Reads `path` — as a terminal of `key` shows it, or absolute — on
    /// that session's host, and shows it in the preview of the window the
    /// session's tab is in, opened for it if closed. Shown only if nothing
    /// else was asked of that preview by the time it comes, and it was not
    /// closed meanwhile; a refusal is said all the same.
    pub(in crate::gui) fn preview_file(&mut self, key: Key, path: String) {
        let window = self.window_of_session(key).unwrap_or_else(|| self.model().active_window());
        let asked = self.previews.ask(window);
        self.read_file(key, path, false, move |shell, FileText { path, text }, cx| {
            if shell.previews.is_latest(window, asked) {
                cx.emit(ShellEvent::Preview(window, Preview { key, path, text: text.into() }));
            } else {
                tracing::debug!(
                    host = key.host,
                    asked,
                    "a file read after another was asked for, or the preview closed"
                );
            }
        });
    }

    /// The preview of `window` closed: a file asked for it and still on
    /// its way opens nothing.
    pub(in crate::gui) fn preview_closed(&mut self, window: WindowId) {
        self.previews.by_window.remove(&window);
    }

    /// Reads `path` on `key`'s host; `then` takes the text. What went
    /// wrong is said, unless `quiet`: a read again on the window's return
    /// that finds the file gone keeps what is shown rather than interrupt.
    fn read_file(
        &mut self,
        key: Key,
        path: String,
        quiet: bool,
        then: impl FnOnce(&mut Shell, FileText, &mut Context<Shell>) + 'static,
    ) {
        let call = Call::ReadFile { session: wire(key), path };
        self.request(key.host, call, move |shell, result, cx| match result {
            CallResult::File(text) => then(shell, text, cx),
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
    shell::later(cx, move |shell, _| shell.preview_file(key, path));
}

/// The panel asks its window to close it.
pub enum PreviewEvent {
    Close,
}

pub struct PreviewPanel {
    shown: Preview,
    /// Counts the files shown: another file starts at its top, the same
    /// one read again stays where it was scrolled to.
    file: usize,
    /// Counts the reads again: only the latest one's answer is taken.
    reloads: u64,
    /// In window pixels: the drag that sets it is in them.
    width: f32,
}

impl EventEmitter<PreviewEvent> for PreviewPanel {}

impl PreviewPanel {
    pub fn new(shown: Preview) -> Self {
        Self { shown, file: 0, reloads: 0, width: WIDTH }
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        self.width = width;
        cx.notify();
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

    /// Reads the file again; `quiet` keeps a failure to itself. The text
    /// comes back to this panel, not to the window: closed by then, or
    /// showing another file, it takes nothing, and nothing is opened for it.
    pub fn reload(&mut self, quiet: bool, cx: &mut Context<Self>) {
        self.reloads += 1;
        let (asked, key, path) = (self.reloads, self.shown.key, self.shown.path.display());
        let panel = cx.weak_entity();
        shell::later(cx, move |shell, _| {
            shell.read_file(key, path, quiet, move |_, text, cx| {
                // Gone with its window, or closed and let go of.
                let _ = panel.update(cx, |panel, cx| panel.reloaded(asked, key, text, cx));
            });
        });
    }

    /// The file read again, taken if this is the latest read and the panel
    /// still shows that file.
    fn reloaded(&mut self, asked: u64, key: Key, FileText { path, text }: FileText, cx: &mut Context<Self>) {
        if asked != self.reloads || key != self.shown.key || path != self.shown.path {
            tracing::debug!(host = key.host, asked, "a file read again after the preview moved on");
            return;
        }
        self.show(Preview { key, path, text: text.into() }, cx);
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
        v_flex()
            .id("preview")
            .debug_selector(|| "preview-panel".into())
            .relative()
            // Beside Changes, both give way in proportion when together
            // they would take more than their share (`window::side`).
            .flex_shrink_1()
            .min_w_0()
            .w(px(self.width))
            .h_full()
            .border_l_1()
            .border_color(chrome.edge)
            .overflow_hidden()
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
            .child(side::edge("preview-edge", side::Edge::Preview))
    }
}
