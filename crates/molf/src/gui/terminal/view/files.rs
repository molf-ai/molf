//! Files into a session (D315): the file goes to the computer the session
//! runs on, and its path into the terminal. A file dropped on a session of
//! this machine is there already — only its path goes. One of another host,
//! a picture from the clipboard wherever the session is, goes to that
//! session's daemon first (`molf_client::upload`), and the path its daemon
//! answers is pasted once every file of the batch has arrived.

use std::{cell::Cell, collections::VecDeque, path::PathBuf, rc::Rc};

use futures::channel::oneshot;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::{
    ClipboardEntry, Context, ExternalPaths, ImageFormat, PathPromptOptions, SharedString, Window, div, prelude::*,
};
use molf_client::upload::{self, Failed};
use molf_proto::{Call, InputEvent};

use super::{TerminalEvent, TerminalView};
use crate::{
    gui::{scale::rems_from_px, shell},
    t,
};

/// How long a batch goes before its strip appears: a screenshot over a
/// good link is there sooner, and a strip that flashes for a moment is
/// only noise.
const STRIP_AFTER: std::time::Duration = std::time::Duration::from_millis(500);

/// One file on its way.
pub(super) struct Item {
    name: String,
    size: u64,
    source: Source,
}

enum Source {
    Disk(PathBuf),
    Bytes(Vec<u8>),
}

/// What a terminal is sending, and to whom: shown in its strip.
pub(super) struct Sending {
    /// The batches after the one going now, each pasted whole when its
    /// last file has arrived.
    queue: VecDeque<Vec<Item>>,
    /// The file going now, its bytes taken so far and its size.
    name: String,
    taken: u64,
    size: u64,
    /// Whether the strip shows yet (`STRIP_AFTER`).
    shown: bool,
    cancelled: Rc<Cell<bool>>,
    _task: gpui_kit::Task<()>,
}

impl TerminalView {
    /// `terminal::SendFile`: the system's own file picker, its choice
    /// treated as dropped here.
    pub(super) fn on_send_file(
        &mut self,
        _: &molf_keymap::actions::terminal::SendFile,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.takes_input() {
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t!("file-pick").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let _ = this.update(cx, |view, cx| view.take_paths(&paths, cx));
        })
        .detach();
    }

    pub(super) fn on_drop_paths(&mut self, paths: &ExternalPaths, _: &mut Window, cx: &mut Context<Self>) {
        self.take_paths(paths.paths(), cx);
        cx.emit(TerminalEvent::Typed);
    }

    /// The files copied in a file manager, or a picture. Files go ahead of
    /// text: a file manager puts their names beside them as text too —
    /// Finder the bare name, Nautilus the paths — and that text is a
    /// stand-in, not what was copied. A picture goes behind it: what was
    /// copied from a page with both is the words. `false` when the paste is
    /// the text one after all.
    pub(super) fn paste_entries(&mut self, entries: &[ClipboardEntry], cx: &mut Context<Self>) -> bool {
        if let Some(paths) = entries.iter().find_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
            _ => None,
        }) {
            self.take_paths(&paths, cx);
            return true;
        }
        if entries.iter().any(|entry| matches!(entry, ClipboardEntry::String(_))) {
            return false;
        }
        let Some(image) = entries.iter().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image),
            _ => None,
        }) else {
            return false;
        };
        let name = pasted_name(chrono::Local::now().naive_local(), image.format);
        let size = image.bytes.len() as u64;
        self.send_items(vec![Item { name, size, source: Source::Bytes(image.bytes.clone()) }], cx);
        cx.emit(TerminalEvent::Typed);
        true
    }

    /// Paths from this machine: their text when the session is here too,
    /// copies over there when it is not. A folder stays behind — it may be
    /// of any size, and that is `rsync`'s work, not a paste.
    fn take_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if !self.takes_input() || paths.is_empty() {
            return;
        }
        let far = shell::shell(cx).read(cx).far_name(self.host);
        let Some(far) = far else {
            let text = paths.iter().map(|path| upload::quoted(&path.to_string_lossy())).collect::<Vec<_>>();
            self.paste_paths(text, cx);
            return;
        };
        if paths.iter().any(|path| path.is_dir()) {
            cx.emit(TerminalEvent::Problem(t!("file-folders-not-sent", host = far.clone())));
        }
        let mut items = Vec::new();
        for path in paths.iter().filter(|path| !path.is_dir()) {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::metadata(path) {
                Ok(meta) => items.push(Item { name, size: meta.len(), source: Source::Disk(path.clone()) }),
                Err(error) => {
                    tracing::warn!(path = %path.display(), "file not read: {error}");
                    cx.emit(TerminalEvent::Problem(t!("file-not-sent", name = name, host = far.clone())));
                }
            }
        }
        self.send_items(items, cx);
    }

    /// Into the queue: one batch goes at a time, each pasted whole.
    fn send_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        if let Some(sending) = &mut self.sending {
            sending.queue.push_back(items);
            return;
        }
        let cancelled = Rc::new(Cell::new(false));
        let task = cx.spawn({
            let cancelled = cancelled.clone();
            async move |this, cx| {
                let shown = cx.background_executor().timer(STRIP_AFTER);
                let (strip, mine) = (this.clone(), cancelled.clone());
                cx.spawn(async move |cx| {
                    shown.await;
                    let _ = strip.update(cx, |view, cx| {
                        // This queue's, not one started after it was stopped.
                        if let Some(sending) = view.sending.as_mut().filter(|s| Rc::ptr_eq(&s.cancelled, &mine)) {
                            sending.shown = true;
                            cx.notify();
                        }
                    });
                })
                .detach();
                let mut batch = Some(items);
                while let Some(items) = batch.take() {
                    let pasted = send_batch(&this, items, &cancelled, cx).await;
                    let next = this.update(cx, |view, cx| {
                        if let Some(paths) = pasted {
                            view.paste_paths(paths, cx);
                        }
                        let next = view.sending.as_mut().and_then(|sending| sending.queue.pop_front());
                        if next.is_none() {
                            view.sending = None;
                        }
                        cx.notify();
                        next
                    });
                    batch = next.ok().flatten().filter(|_| !cancelled.get());
                }
                let _ = this.update(cx, |view, cx| {
                    view.sending = None;
                    cx.notify();
                });
            }
        });
        self.sending = Some(Sending {
            queue: VecDeque::new(),
            name: String::new(),
            taken: 0,
            size: 0,
            shown: false,
            cancelled,
            _task: task,
        });
    }

    /// The paths, as one paste.
    fn paste_paths(&self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.send(InputEvent::Paste { data: upload::paste_text(&paths).into_bytes() }, cx);
    }

    /// The cross on the strip: the file going now is deleted over there,
    /// and the queued ones never leave.
    fn stop_sending(&mut self, cx: &mut Context<Self>) {
        if let Some(sending) = self.sending.take() {
            sending.cancelled.set(true);
            // Dropping the task drops the upload, which tells the daemon.
            drop(sending);
            cx.notify();
        }
    }

    /// "Sending shot.png to rednite · 1.2 of 3.4 MB" with a cross, under
    /// the terminal, once a batch has gone on for a while.
    pub(super) fn sending_strip(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let sending = self.sending.as_ref().filter(|sending| sending.shown)?;
        let far = shell::shell(cx).read(cx).far_name(self.host);
        let (name, taken, size) = (sending.name.clone(), megabytes(sending.taken), megabytes(sending.size));
        let text = match far {
            Some(host) => t!("file-sending", name = name, host = host, taken = taken, size = size),
            None => t!("file-saving", name = name, taken = taken, size = size),
        };
        let theme = cx.theme();
        Some(
            h_flex()
                .debug_selector(|| "file-sending".into())
                .w_full()
                .gap(rems_from_px(8.))
                .px(rems_from_px(8.))
                .py(rems_from_px(2.))
                .border_t_1()
                .border_color(theme.border)
                .items_center()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(div().flex_1().truncate().child(SharedString::from(text)))
                .child(
                    Button::new("file-stop")
                        .debug_selector(|| "file-stop".into())
                        .icon(IconName::Close)
                        .ghost()
                        .xsmall()
                        .tooltip(t!("file-stop"))
                        .on_click(cx.listener(|view, _, _, cx| view.stop_sending(cx))),
                ),
        )
    }

    /// While files from outside are held over the terminal: a frame, and
    /// for a session elsewhere where they will go.
    pub(super) fn drop_hint(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let far = shell::shell(cx).read(cx).far_name(self.host);
        let theme = cx.theme();
        // `drag_over`, not `group_drag_over`: GPUI gives an element no
        // hitbox for a group drag style alone, and without one the style is
        // never applied — the frame did not show at all. The hint covers the
        // panel, so its own hitbox is hovered exactly when the panel is; it
        // does not block, so the drop still lands on the panel.
        div()
            .id("drop-hint")
            .absolute()
            .inset(rems_from_px(6.))
            .invisible()
            .drag_over::<ExternalPaths>(|style, _, _, _| style.visible())
            .border_2()
            .border_dashed()
            .border_color(theme.primary)
            .rounded(rems_from_px(8.))
            .bg(theme.primary.opacity(0.06))
            .flex()
            .items_center()
            .justify_center()
            .children(far.map(|host| {
                h_flex()
                    .gap(rems_from_px(10.))
                    .px(rems_from_px(16.))
                    .py(rems_from_px(10.))
                    .rounded(rems_from_px(8.))
                    .bg(theme.popover)
                    .border_1()
                    .border_color(theme.border)
                    .text_color(theme.popover_foreground)
                    .text_sm()
                    .debug_selector(|| "drop-to".into())
                    .child(gpui_kit::component::Icon::new(IconName::ArrowUp).text_color(theme.primary))
                    .child(SharedString::from(t!("file-drop-to", host = host)))
            }))
    }

    #[cfg(test)]
    pub(crate) fn sending(&self) -> Option<(String, u64, u64, bool)> {
        self.sending.as_ref().map(|s| (s.name.clone(), s.taken, s.size, s.shown))
    }
}

/// One batch, file after file, through the session's daemon; the paths to
/// paste once all are there. A file that does not arrive is said, and the
/// batch ends there: half of a set of screenshots is not what was meant.
async fn send_batch(
    this: &gpui_kit::WeakEntity<TerminalView>,
    items: Vec<Item>,
    cancelled: &Rc<Cell<bool>>,
    cx: &mut gpui_kit::AsyncApp,
) -> Option<Vec<String>> {
    let Ok((host, far)) = this.update(cx, |view, cx| (view.host, shell::shell(cx).read(cx).far_name(view.host))) else {
        return None;
    };
    let mut paths = Vec::new();
    for item in items {
        let (name, size) = (item.name.clone(), item.size);
        let _ = this.update(cx, |view, cx| {
            if let Some(sending) = &mut view.sending {
                (sending.name, sending.taken, sending.size) = (name.clone(), 0, size);
                cx.notify();
            }
        });
        let mut source: Box<dyn std::io::Read> = match item.source {
            Source::Disk(path) => match std::fs::File::open(&path) {
                Ok(file) => Box::new(file),
                Err(error) => Box::new(Unreadable(Some(error))),
            },
            Source::Bytes(bytes) => Box::new(std::io::Cursor::new(bytes)),
        };
        // The window's way to the daemon: the link's own calls, whose
        // answers come in order with the rest of its news, and which the
        // stand-in daemon of the tests answers too.
        // A task of its own for each call, not the app borrowed in place:
        // the cancel of an upload dropped with its view or its cross is
        // sent from that drop, inside an update already.
        let (app, executor) = (cx.clone(), cx.foreground_executor().clone());
        let call = move |call: Call| {
            let (tx, rx) = oneshot::channel();
            let app = app.clone();
            executor
                .spawn(async move {
                    app.update(|cx| {
                        shell::later(cx, move |shell, _| {
                            shell.request(host, call, move |_, result, _| {
                                let _ = tx.send(result);
                            })
                        })
                    })
                })
                .detach();
            rx
        };
        let progress = {
            let (this, app) = (this.clone(), cx.clone());
            move |taken| {
                let _ = this.update(&mut app.clone(), |view, cx| {
                    if let Some(sending) = &mut view.sending {
                        sending.taken = taken;
                        cx.notify();
                    }
                });
            }
        };
        let cancelled = cancelled.clone();
        match upload::send(call, &item.name, size, &mut source, progress, move || cancelled.get()).await {
            Ok(path) => paths.push(upload::quoted(&path.to_string_lossy())),
            Err(Failed::Cancelled) => return None,
            Err(failed) => {
                tracing::warn!(host, file = %item.name, "file not sent: {failed:?}");
                let said = match &far {
                    Some(host) => t!("file-not-sent", name = item.name.clone(), host = host.clone()),
                    None => t!("file-not-saved", name = item.name.clone()),
                };
                let _ = this.update(cx, |_, cx| cx.emit(TerminalEvent::Problem(said)));
                return None;
            }
        }
    }
    Some(paths)
}

/// A file that would not open: its error, at the first read.
struct Unreadable(Option<std::io::Error>);

impl std::io::Read for Unreadable {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(self.0.take().unwrap_or_else(|| std::io::ErrorKind::Other.into()))
    }
}

/// A picture from the clipboard has no name of its own: the moment it was
/// pasted, and the extension of its format — an agent tells a picture from
/// other files by it (Claude Code 2.1.306: png, jpg, gif, webp).
pub(super) fn pasted_name(now: chrono::NaiveDateTime, format: ImageFormat) -> String {
    format!("pasted-{}.{}", now.format("%Y%m%d-%H%M%S"), format.extension())
}

/// Bytes as megabytes with one decimal: what the strip counts in.
pub(super) fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_picture_is_named_by_its_moment_and_format() {
        let at = chrono::NaiveDate::from_ymd_opt(2026, 11, 8).unwrap().and_hms_opt(9, 5, 7).unwrap();
        assert_eq!(pasted_name(at, ImageFormat::Png), "pasted-20261108-090507.png");
        assert_eq!(pasted_name(at, ImageFormat::Jpeg), "pasted-20261108-090507.jpg");
    }

    #[test]
    fn sizes_are_megabytes_with_one_decimal() {
        assert_eq!(megabytes(1_234_567), "1.2");
        assert_eq!(megabytes(3_400_000), "3.4");
        assert_eq!(megabytes(0), "0.0");
    }
}
