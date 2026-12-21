//! Files into a session: the file goes to the computer the session
//! runs on, and its path into the terminal. A file dropped on a session of
//! this machine is there already — only its path goes. One of another host,
//! a picture from the clipboard wherever the session is, goes to that
//! session's daemon first (`molf_client::upload`), and the path its daemon
//! answers is pasted once every file of the batch has arrived.
//!
//! A batch that takes a while is an Activity entry: "Sending
//! screenshot.png", its bar, Stop. One that did not arrive is a failure the
//! person caused — a toast with Retry, kept in the list until Retry or its
//! cross. Nothing is drawn on the terminal itself but the tint of a drop.

use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    path::PathBuf,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use futures::{SinkExt as _, channel::mpsc};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    ClipboardEntry, Context, ExternalPaths, ImageFormat, PathPromptOptions, TestSupportExt as _, Window, div,
    prelude::*,
};
use molf_client::upload::{self, Failed};
use molf_core::activity::{Act, Kind, NotSent, Progress, Scope, What};
use molf_proto::InputEvent;

use super::{TerminalEvent, TerminalView};
use crate::{
    gui::{
        activity::{Entry, Source as Origin},
        shell,
    },
    t,
};

/// How long a batch goes before it shows in Activity: a screenshot over a
/// good link is there sooner, and an entry that flashes for a moment is
/// only noise.
const SHOWN_AFTER: std::time::Duration = std::time::Duration::from_millis(500);

/// How many pieces of a file are read before the upload has taken them.
/// The file is read on another thread (`read_aside`); this is how far that
/// thread gets ahead, and more would only be more of the file held in
/// memory.
const READ_AHEAD: usize = 16;

/// Batches are numbered across every terminal: the number is their entry's
/// source in the one Activity list.
static BATCHES: AtomicU64 = AtomicU64::new(1);

/// One file on its way.
#[derive(Clone)]
pub(super) struct Item {
    name: String,
    size: u64,
    source: Source,
}

#[derive(Clone)]
enum Source {
    Disk(PathBuf),
    Bytes(Vec<u8>),
}

/// What a terminal is sending.
pub(super) struct Sending {
    /// The batch going now, by its number.
    batch: u64,
    /// The batches after it, each pasted whole when its last file has
    /// arrived.
    queue: VecDeque<(u64, Vec<Item>)>,
    /// The file going now, its bytes taken so far and its size.
    name: String,
    taken: u64,
    size: u64,
    /// How many files the batch going now has.
    files: u32,
    /// Whether its entry shows yet (`SHOWN_AFTER`).
    shown: bool,
    cancelled: Rc<Cell<bool>>,
    _task: gpui_kit::Task<()>,
}

/// Batches that did not arrive, kept for Retry: their entries stay in
/// Activity until Retry or a cross.
pub(super) type FailedBatches = HashMap<u64, Vec<Item>>;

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
        let Some(_) = far else {
            let text = paths.iter().map(|path| upload::quoted(&path.to_string_lossy())).collect::<Vec<_>>();
            self.paste_paths(text, cx);
            return;
        };
        // A rule, not a failure: said once, as a note.
        if paths.iter().any(|path| path.is_dir()) {
            let scope = Scope::Session(self.address().0);
            shell::later(cx, move |shell, cx| shell.say(Entry::brief(scope, Kind::Note, What::FoldersNotSent), cx));
        }
        let mut items = Vec::new();
        for path in paths.iter().filter(|path| !path.is_dir()) {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::metadata(path) {
                Ok(meta) => items.push(Item { name, size: meta.len(), source: Source::Disk(path.clone()) }),
                Err(error) => {
                    tracing::warn!(path = %path.display(), "file not read: {error}");
                    let scope = Scope::Session(self.address().0);
                    let what = What::NotSent { name, why: NotSent::Unreadable };
                    shell::later(cx, move |shell, cx| shell.say(Entry::brief(scope, Kind::Failure, what), cx));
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
        let batch = BATCHES.fetch_add(1, Ordering::Relaxed);
        if let Some(sending) = &mut self.sending {
            sending.queue.push_back((batch, items));
            return;
        }
        let files = items.len() as u32;
        let cancelled = Rc::new(Cell::new(false));
        let task = cx.spawn({
            let cancelled = cancelled.clone();
            async move |this, cx| {
                let mut next = Some((batch, items));
                while let Some((batch, items)) = next.take() {
                    let shown = cx.background_executor().timer(SHOWN_AFTER);
                    let (view, mine) = (this.clone(), cancelled.clone());
                    cx.spawn(async move |cx| {
                        shown.await;
                        let _ = view.update(cx, |view, cx| {
                            // This batch's, not one started after it.
                            if let Some(sending) = view
                                .sending
                                .as_mut()
                                .filter(|s| Rc::ptr_eq(&s.cancelled, &mine) && s.batch == batch && !mine.get())
                            {
                                sending.shown = true;
                                view.show_sending(cx);
                            }
                        });
                    })
                    .detach();
                    let kept = items.clone();
                    let outcome = send_batch(&this, items, &cancelled, cx).await;
                    next = this
                        .update(cx, |view, cx| {
                            view.batch_ended(batch, kept, outcome, cx);
                            let next = view.sending.as_mut().and_then(|sending| sending.queue.pop_front());
                            match (&next, view.sending.as_mut()) {
                                (Some((batch, items)), Some(sending)) => {
                                    sending.batch = *batch;
                                    sending.files = items.len() as u32;
                                    sending.shown = false;
                                }
                                _ => view.sending = None,
                            }
                            cx.notify();
                            next
                        })
                        .ok()
                        .flatten()
                        .filter(|_| !cancelled.get());
                }
                let _ = this.update(cx, |view, cx| {
                    view.sending = None;
                    cx.notify();
                });
            }
        });
        self.sending = Some(Sending {
            batch,
            queue: VecDeque::new(),
            name: String::new(),
            taken: 0,
            size: 0,
            files,
            shown: false,
            cancelled,
            _task: task,
        });
    }

    /// A batch is over: its paths pasted, or its failure an entry with
    /// Retry; either way the entry of its going leaves.
    fn batch_ended(&mut self, batch: u64, items: Vec<Item>, outcome: Outcome, cx: &mut Context<Self>) {
        let source = Origin::Upload(batch);
        let scope = Scope::Session(self.address().0);
        match outcome {
            Outcome::Sent(paths) => {
                self.paste_paths(paths, cx);
                shell::later(cx, move |shell, cx| shell.dismiss(&source, cx));
            }
            Outcome::Stopped => shell::later(cx, move |shell, cx| shell.dismiss(&source, cx)),
            Outcome::NotSent { name, why } => {
                self.failed.insert(batch, items);
                let what = What::NotSent { name, why };
                let entry = Entry::new(source, scope, Kind::Failure, what).by_person().with_acts(vec![Act::Retry]);
                shell::later(cx, move |shell, cx| shell.put(entry, cx));
            }
        }
    }

    /// Retry on a batch that did not arrive: the whole of it again, as one
    /// paste — half of a set of screenshots is not what was meant.
    pub fn retry_batch(&mut self, batch: u64, cx: &mut Context<Self>) {
        if let Some(items) = self.failed.remove(&batch) {
            self.send_items(items, cx);
        }
    }

    /// A batch that did not arrive, closed without a Retry.
    pub fn forget_batch(&mut self, batch: u64) {
        self.failed.remove(&batch);
    }

    /// The batch going now as an entry: "Sending shot.png", how far, Stop.
    fn show_sending(&self, cx: &mut Context<Self>) {
        let Some(sending) = self.sending.as_ref().filter(|sending| sending.shown) else { return };
        let what = What::Sending { name: sending.name.clone(), files: sending.files };
        let progress = Progress { done: sending.taken, total: Some(sending.size) };
        let entry = Entry::new(Origin::Upload(sending.batch), Scope::Session(self.address().0), Kind::Progress, what)
            .with_progress(progress)
            .with_acts(vec![Act::Cancel]);
        shell::later(cx, move |shell, cx| shell.put(entry, cx));
    }

    /// The paths, as one paste.
    fn paste_paths(&self, paths: Vec<String>, cx: &mut Context<Self>) {
        self.send(InputEvent::Paste { data: upload::paste_text(&paths).into_bytes() }, cx);
    }

    /// Stop on its entry: the file going now is deleted over there, and
    /// the queued ones never leave.
    pub fn stop_sending(&mut self, cx: &mut Context<Self>) {
        if let Some(sending) = self.sending.take() {
            sending.cancelled.set(true);
            let sources: Vec<Origin> = std::iter::once(sending.batch)
                .chain(sending.queue.iter().map(|(batch, _)| *batch))
                .map(Origin::Upload)
                .collect();
            // Dropping the task drops the upload, which tells the daemon.
            drop(sending);
            shell::later(cx, move |shell, cx| {
                for source in &sources {
                    shell.dismiss(source, cx);
                }
            });
            cx.notify();
        }
    }

    /// While files from outside are held over the terminal: the panel
    /// tinted, faintly, with the accent — no frame, no words, the same for a
    /// session here and one elsewhere. It answers only "this can take
    /// them, and it is this panel", as VS Code's terminal does
    /// (`terminal.dropBackground`).
    pub(super) fn drop_hint(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        // Only while something is dragged: an element that is always
        // there, merely invisible, is laid out with every frame for nothing.
        if !cx.has_active_drag() {
            return None;
        }
        let tint = cx.theme().primary.opacity(0.08);
        // `drag_over`, not `group_drag_over`: GPUI gives an element no
        // hitbox for a group drag style alone, and without one the style is
        // never applied. The hint covers the panel, so its own hitbox is
        // hovered exactly when the panel is; it does not block, so the drop
        // still lands on the panel.
        Some(
            div()
                .id("drop-hint")
                .test_support()
                .absolute()
                .inset_0()
                .invisible()
                .drag_over::<ExternalPaths>(move |style, _, _, _| style.visible().bg(tint)),
        )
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
) -> Outcome {
    let Ok(host) = this.update(cx, |view, _| view.host) else {
        return Outcome::Stopped;
    };
    let files = items.len() as u32;
    let mut paths = Vec::new();
    for item in items {
        let (name, size) = (item.name.clone(), item.size);
        let _ = this.update(cx, |view, cx| {
            if let Some(sending) = &mut view.sending {
                (sending.name, sending.taken, sending.size, sending.files) = (name.clone(), 0, size, files);
                view.show_sending(cx);
            }
        });
        let (pieces, _reader) = read_aside(item.source, size, cx);
        let call = crate::gui::host::link::calls(host, cx);
        let progress = {
            let (this, app) = (this.clone(), cx.clone());
            move |taken| {
                let _ = this.update(&mut app.clone(), |view, cx| {
                    if let Some(sending) = &mut view.sending {
                        sending.taken = taken;
                        view.show_sending(cx);
                    }
                });
            }
        };
        let cancelled = cancelled.clone();
        match upload::send_pieces(call, &item.name, size, pieces, progress, move || cancelled.get()).await {
            Ok(path) => paths.push(upload::quoted(&path.to_string_lossy())),
            Err(Failed::Cancelled) => return Outcome::Stopped,
            Err(failed) => {
                tracing::warn!(host, file = %item.name, "file not sent: {failed:?}");
                let why = match failed {
                    Failed::Read(_) => NotSent::Unreadable,
                    _ => NotSent::Refused,
                };
                return Outcome::NotSent { name: item.name, why };
            }
        }
    }
    Outcome::Sent(paths)
}

/// How a batch ended.
enum Outcome {
    /// Every file arrived: their paths, to paste.
    Sent(Vec<String>),
    /// Stopped, or its terminal went.
    Stopped,
    /// This file did not arrive, and the batch ended there.
    NotSent { name: String, why: NotSent },
}

/// The pieces of a file, opened and read away from the window's thread: a
/// file on a share or a slow stick takes its time, and read here the
/// window would stand still for every piece of it. A file that does not
/// open, or stops reading, is an error among the pieces — the upload ends
/// on it as on any read that failed. The reading lasts as long as the task
/// is held, and stops when nobody takes the pieces any more.
fn read_aside(
    source: Source,
    size: u64,
    cx: &gpui_kit::AsyncApp,
) -> (mpsc::Receiver<std::io::Result<Vec<u8>>>, gpui_kit::Task<()>) {
    let (mut read, pieces) = mpsc::channel(READ_AHEAD);
    let reader = cx.background_executor().spawn(async move {
        let source: Box<dyn std::io::Read + Send> = match source {
            Source::Disk(path) => match std::fs::File::open(&path) {
                Ok(file) => Box::new(file),
                Err(error) => {
                    // Nobody to tell: the upload was dropped meanwhile.
                    let _ = read.send(Err(error)).await;
                    return;
                }
            },
            Source::Bytes(bytes) => Box::new(std::io::Cursor::new(bytes)),
        };
        for piece in upload::cut(source, size) {
            if read.send(piece).await.is_err() {
                break;
            }
        }
    });
    (pieces, reader)
}

/// A picture from the clipboard has no name of its own: the moment it was
/// pasted, and the extension of its format — an agent tells a picture from
/// other files by it (Claude Code 2.1.306: png, jpg, gif, webp).
pub(super) fn pasted_name(now: chrono::NaiveDateTime, format: ImageFormat) -> String {
    format!("pasted-{}.{}", now.format("%Y%m%d-%H%M%S"), format.extension())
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
}
