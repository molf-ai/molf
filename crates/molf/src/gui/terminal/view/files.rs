//! Files dropped on a terminal or pasted into it (D451): what reaches the
//! program is their paths, the way every terminal hands a dropped file to
//! its shell. A session on this machine is handed the paths here. A session
//! of another host is handed paths there: each file goes to that host
//! first, the way the chat's pictures go (D364), and once all of them are
//! there their paths are pasted — or nothing is, and the person is told
//! why. A clipboard picture for a remote session is staged as a temporary
//! PNG, uploaded, and removed here. Its host path is pasted for Claude Code
//! to turn into `[Image #N]` (D365). Local clipboard handling stays unchanged.

#[cfg(test)]
use std::cell::RefCell;
use std::{
    collections::VecDeque,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::component::{ActiveTheme as _, Sizable as _, spinner::Spinner};
use gpui_kit::{
    AnyElement, App, AsyncApp, ClipboardEntry, Context, ExternalPaths, Role, SharedString, Task, WeakEntity, Window,
    div, prelude::*,
};
use molf_proto::{InputEvent, SessionId, UPLOAD_MAX};

use super::{TerminalEvent, TerminalView};
use crate::{
    gui::{chat::pictures, scale::rems_from_px, shell, table::HostId, upload},
    t,
};

/// Files in one drop at most: a handful, not a selection dropped by
/// mistake — what goes to another host cannot be called back.
const MOST: usize = 20;

/// What is on its way to the session's host, and what waits behind it.
#[derive(Default)]
pub(super) struct Files {
    sending: Option<Sending>,
    /// Drops and pastes that came while one was on its way: sent after it,
    /// so that their paths land in the order they came.
    waiting: VecDeque<Batch>,
    /// Every paste the terminal made: the tests' stand-in daemon has no
    /// line for input to go down.
    #[cfg(test)]
    pub(super) pasted: RefCell<Vec<String>>,
}

/// One drop or paste.
struct Batch {
    files: Vec<File>,
    /// The process the paths are for: one that replaced it meanwhile gets
    /// none of them.
    incarnation: u32,
}

enum File {
    /// A file on this machine, read when its turn comes.
    Path { path: PathBuf, clipboard: bool },
    /// A picture from the clipboard, as it was there.
    Picture(Vec<u8>),
}

/// The batch on its way, and how far it is.
struct Sending {
    host: String,
    sent: u64,
    size: u64,
    _task: Task<()>,
}

/// A file made ready to go: named, measured, a picture made a kind the
/// agent takes.
struct Ready {
    name: String,
    size: u64,
    path: PathBuf,
    /// Kept across the upload, including failures and cancellation.
    _temp: Option<tempfile::NamedTempFile>,
}

impl TerminalView {
    /// Files dropped on the screen: their paths for the program, and the
    /// keyboard here for what goes with them.
    pub(super) fn on_drop_files(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.hand_over(paths.paths().to_vec(), window, cx);
    }

    /// `Paste`, by its key or the menu: text as it always was; files copied
    /// in a file manager as a drop of them; a picture alone by the path it
    /// gets on the session's host.
    pub(in crate::gui) fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let item = cx.read_from_clipboard().unwrap_or_else(|| gpui_kit::ClipboardItem { entries: Vec::new() });
        // `ClipboardItem::text` also synthesizes text from file paths.
        // Only real text takes priority over files on a remote session.
        if self.far_host(cx).is_none()
            || item
                .entries()
                .iter()
                .any(|entry| matches!(entry, ClipboardEntry::String(text) if !text.text().is_empty()))
        {
            if let Some(text) = item.text() {
                self.paste_text(text, window, cx);
            }
            return;
        }
        let mut paths: Vec<PathBuf> = item
            .entries()
            .iter()
            .flat_map(|entry| match entry {
                ClipboardEntry::ExternalPaths(paths) => paths.paths().to_vec(),
                _ => Vec::new(),
            })
            .collect();
        if paths.is_empty() {
            paths = clipboard_file_urls();
        }
        if !paths.is_empty() {
            return self.enqueue(paths.into_iter().map(|path| File::Path { path, clipboard: true }).collect(), cx);
        }
        let picture = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image.bytes.clone()),
            _ => None,
        });
        if let Some(bytes) = picture {
            self.enqueue(vec![File::Picture(bytes)], cx);
        }
    }

    /// Paths for the program: as they are to a session here; to one of
    /// another host, the paths the files get there.
    fn hand_over(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() || !self.running() {
            return;
        }
        if self.far_host(cx).is_none() {
            let words: Vec<String> = paths.iter().map(|path| shell_word(&path.to_string_lossy())).collect();
            return self.paste_text(words.join(" "), window, cx);
        }
        self.enqueue(paths.into_iter().map(|path| File::Path { path, clipboard: false }).collect(), cx);
    }

    /// The session's host by name, when it is another machine than this
    /// one: a path from here means nothing there. A host `ssh` reaches that
    /// turns out to be this machine takes the paths from here, as a
    /// `file://` link is judged (T8).
    fn far_host(&self, cx: &App) -> Option<String> {
        let shell = shell::shell(cx).read(cx);
        shell.far_name(self.host).filter(|_| shell.machine_of(self.host).hostname != molf_platform::system::hostname())
    }

    fn enqueue(&mut self, files: Vec<File>, cx: &mut Context<Self>) {
        if !self.running() {
            return;
        }
        self.files.waiting.push_back(Batch { files, incarnation: self.info.incarnation });
        self.send_next(cx);
    }

    /// The next batch on its way, once the one before it is done.
    fn send_next(&mut self, cx: &mut Context<Self>) {
        if self.files.sending.is_some() {
            return;
        }
        let Batch { files, incarnation } = loop {
            let Some(batch) = self.files.waiting.pop_front() else { return };
            if batch.incarnation == self.info.incarnation && self.running() {
                break batch;
            }
            shell::later(cx, |shell, cx| shell.notice(t!("error-stale-incarnation"), cx));
        };
        let Some(far) = self.far_host(cx) else { return };
        let (host, session) = (self.host, self.session);
        let task = cx.spawn({
            let far = far.clone();
            async move |this, cx| {
                let sent = send_batch(this.clone(), host, session, far, files, cx).await;
                let _ = this.update(cx, |this, cx| {
                    this.files.sending = None;
                    match sent {
                        Ok(words) => this.paste_sent(words, incarnation, cx),
                        Err(said) => shell::later(cx, move |shell, cx| shell.notice(said, cx)),
                    }
                    this.send_next(cx);
                    cx.notify();
                });
            }
        });
        self.files.sending = Some(Sending { host: far, sent: 0, size: 0, _task: task });
        cx.notify();
    }

    /// The paths a batch got, pasted as one, for the process they were
    /// dropped on.
    fn paste_sent(&mut self, words: String, incarnation: u32, cx: &mut Context<Self>) {
        if incarnation != self.info.incarnation {
            return shell::later(cx, |shell, cx| shell.notice(t!("error-stale-incarnation"), cx));
        }
        self.send(InputEvent::Paste { data: words.into_bytes() }, cx);
        cx.emit(TerminalEvent::Typed);
    }

    fn progress(&mut self, sent: Option<u64>, size: Option<u64>, cx: &mut Context<Self>) {
        if let Some(sending) = self.files.sending.as_mut() {
            sending.sent = sent.unwrap_or(sending.sent);
            sending.size = size.unwrap_or(sending.size);
            cx.notify();
        }
    }

    /// While files are on their way to another host: where, and how far,
    /// over the terminal's corner — above the dictation pill when that is
    /// there too.
    pub(super) fn sending_pill(&self, above_another: bool, cx: &App) -> Option<AnyElement> {
        let sending = self.files.sending.as_ref()?;
        let host = sending.host.as_str();
        let percent = (sending.sent * 100).checked_div(sending.size).unwrap_or(0);
        let said = SharedString::from(t!("terminal-upload-progress", host = host, percent = percent));
        let theme = cx.theme();
        Some(
            div()
                .id("terminal-upload")
                .debug_selector(|| "terminal-upload".to_string())
                .role(Role::Status)
                .aria_label(said.clone())
                .absolute()
                .right(rems_from_px(12.))
                .bottom(rems_from_px(if above_another { 46. } else { 12. }))
                .h(rems_from_px(26.))
                .flex()
                .items_center()
                .gap(rems_from_px(7.))
                .pl(rems_from_px(10.))
                .pr(rems_from_px(12.))
                .rounded_full()
                .border_1()
                .shadow_md()
                .text_xs()
                .occlude()
                .text_color(theme.popover_foreground)
                .bg(theme.popover)
                .border_color(theme.border)
                .child(Spinner::new().xsmall().color(theme.muted_foreground))
                .child(said)
                .into_any_element(),
        )
    }

    #[cfg(test)]
    pub(in crate::gui) fn pasted_for_tests(&self) -> Vec<String> {
        self.files.pasted.borrow().clone()
    }

    /// What a paste sends, noted for the tests.
    #[cfg(test)]
    pub(super) fn note_paste(&self, event: &InputEvent) {
        if let InputEvent::Paste { data } = event {
            self.files.pasted.borrow_mut().push(String::from_utf8_lossy(data).into_owned());
        }
    }
}

/// GPUI 0.3.8 reads NSFilenamesPboardType; some apps publish only modern
/// file URLs. Ask AppKit for those only after ruling out a text paste.
#[cfg(all(target_os = "macos", not(test)))]
fn clipboard_file_urls() -> Vec<PathBuf> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL};
    use objc2_foundation::NSURL;

    let Some(items) = NSPasteboard::generalPasteboard().pasteboardItems() else { return Vec::new() };
    items
        .iter()
        .filter_map(|item| {
            // AppKit's constant is available on every supported macOS.
            let text = item.stringForType(unsafe { NSPasteboardTypeFileURL })?;
            let url = NSURL::URLWithString(&text)?;
            if !url.isFileURL() {
                return None;
            }
            url.path().map(|path| PathBuf::from(path.to_string()))
        })
        .collect()
}

#[cfg(any(not(target_os = "macos"), test))]
fn clipboard_file_urls() -> Vec<PathBuf> {
    Vec::new()
}

/// One batch to `host`, a file at a time. All paths are withheld until
/// every file arrives; validation rejects folders and oversize files before
/// the first upload, and reads stay bounded if a file grows meanwhile.
async fn send_batch(
    view: WeakEntity<TerminalView>,
    host: HostId,
    session: SessionId,
    far: String,
    files: Vec<File>,
    cx: &mut AsyncApp,
) -> Result<String, String> {
    let ready = {
        let far = far.clone();
        cx.background_executor().spawn(async move { ready(files, &far) }).await?
    };
    let size = ready.iter().map(|file| file.size).sum();
    let _ = view.update(cx, |view, cx| view.progress(None, Some(size), cx));
    let mut words = Vec::with_capacity(ready.len());
    let mut before = 0;
    for Ready { name, size, path, _temp } in ready {
        let bytes = cx.background_executor().spawn(async move { read_file(&path) }).await?;
        let progress = view.clone();
        let sent = upload::send(host, session, name.clone(), Arc::new(bytes), cx, move |sent, cx| {
            let _ = progress.update(cx, |view, cx| view.progress(Some(before + sent), None, cx));
        })
        .await;
        let path = sent.map_err(|error| {
            tracing::warn!(host, session = session.0, "not uploaded: {error}");
            let reason = crate::errors::describe(&error);
            t!("terminal-upload-failed", name = name.as_str(), host = far.as_str(), reason = reason.as_str())
        })?;
        before += size;
        words.push(shell_word(&path.display()));
    }
    Ok(words.join(" "))
}

/// Off the main thread: validate all files before starting a batch and
/// stage clipboard images separately, without modifying the originals.
fn ready(files: Vec<File>, far: &str) -> Result<Vec<Ready>, String> {
    if files.len() > MOST {
        return Err(t!("terminal-upload-too-many", most = MOST));
    }
    files
        .into_iter()
        .map(|file| match file {
            File::Path { path, clipboard } => {
                let name = file_name(&path);
                let meta = std::fs::metadata(&path).map_err(|error| unreadable(&path, error))?;
                if meta.is_dir() {
                    return Err(t!("terminal-upload-folder", name = name.as_str(), host = far));
                }
                // A FIFO or device must never block a background worker.
                if !meta.is_file() {
                    return Err(t!("terminal-upload-not-file", name = name.as_str()));
                }
                check_size(meta.len(), &name)?;
                std::fs::File::open(&path).map_err(|error| unreadable(&path, error))?;
                if clipboard && pictures::named_as_picture(&path) {
                    return picture_ready(read_file(&path)?);
                }
                Ok(Ready { name, size: meta.len(), path, _temp: None })
            }
            File::Picture(bytes) => picture_ready(bytes),
        })
        .collect()
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

fn check_size(size: u64, name: &str) -> Result<(), String> {
    if size > UPLOAD_MAX {
        return Err(t!("terminal-upload-too-large", name = name, megabytes = (UPLOAD_MAX >> 20).to_string()));
    }
    if size == 0 {
        return Err(t!("terminal-upload-empty", name = name));
    }
    Ok(())
}

fn unreadable(path: &Path, error: std::io::Error) -> String {
    tracing::warn!(path = %path.display(), %error, "upload source could not be read");
    t!("terminal-upload-unreadable", name = file_name(path))
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(UPLOAD_MAX + 1).read_to_end(&mut bytes))
        .map_err(|error| unreadable(path, error))?;
    check_size(bytes.len() as u64, &file_name(path))?;
    Ok(bytes)
}

fn picture_ready(bytes: Vec<u8>) -> Result<Ready, String> {
    check_size(bytes.len() as u64, "clipboard.png")?;
    let bytes = pictures::as_png(bytes).ok_or_else(|| t!("terminal-upload-picture-unreadable"))?;
    check_size(bytes.len() as u64, "clipboard.png")?;
    let save_failed = |error| {
        tracing::warn!(%error, "clipboard PNG could not be staged");
        t!("terminal-upload-picture-save-failed")
    };
    let mut temp = tempfile::Builder::new().prefix("flof-clipboard-").suffix(".png").tempfile().map_err(save_failed)?;
    temp.write_all(&bytes).map_err(save_failed)?;
    Ok(Ready {
        name: "clipboard.png".into(),
        size: bytes.len() as u64,
        path: temp.path().to_path_buf(),
        _temp: Some(temp),
    })
}

/// A path as a shell takes it, the way terminals paste a dropped file: what
/// is special to a shell escaped with a backslash, the rest as it is — so a
/// daemon's upload path goes bare. Not in quotes: Claude Code splits a
/// paste at a space before a `/` and takes each piece that is a picture's
/// path as a picture (D365), and between two quoted paths the space is
/// before a quote. A path with a control character in it cannot be
/// escaped that way (a backslash before a newline is no newline) and goes
/// in single quotes.
fn shell_word(path: &str) -> String {
    if path.chars().any(char::is_control) {
        return crate::gui::worktrees::quote(path);
    }
    let mut word = String::with_capacity(path.len() + 8);
    for c in path.chars() {
        // Letters of any script are a shell's plain word characters; of
        // ASCII, these few are too.
        if c.is_ascii() && !(c.is_ascii_alphanumeric() || "/._-+,:@%".contains(c)) {
            word.push('\\');
        }
        word.push(c);
    }
    word
}

#[cfg(test)]
mod tests {
    use super::{picture_ready, read_file, shell_word};

    #[test]
    fn a_staged_clipboard_png_is_removed_with_its_owner() {
        let mut tiff = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(3, 2).write_to(&mut tiff, image::ImageFormat::Tiff).unwrap();
        let staged = picture_ready(tiff.into_inner()).unwrap();
        let path = staged.path.clone();
        assert_eq!(path.extension().unwrap(), "png");
        let bytes = read_file(&path).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Png);
        drop(staged);
        assert!(!path.exists(), "success, errors and cancelled tasks all drop the same owner");
    }

    #[test]
    fn a_file_that_grew_after_validation_is_still_refused() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(molf_proto::UPLOAD_MAX + 1).unwrap();
        assert!(read_file(file.path()).is_err());
    }

    #[test]
    fn a_path_is_escaped_for_a_shell_as_terminals_paste_it() {
        assert_eq!(shell_word("/run/user/1000/molf/uploads/3/7.png"), "/run/user/1000/molf/uploads/3/7.png");
        assert_eq!(
            shell_word("/Users/me/Desktop/Screenshot 2026-10-20 at 12.00.00.png"),
            r"/Users/me/Desktop/Screenshot\ 2026-10-20\ at\ 12.00.00.png"
        );
        assert_eq!(shell_word("/tmp/it's (1) $HOME~.txt"), r"/tmp/it\'s\ \(1\)\ \$HOME\~.txt");
        assert_eq!(shell_word("/tmp/снимок экрана.png"), r"/tmp/снимок\ экрана.png");
        assert_eq!(shell_word("/tmp/a\nb"), "'/tmp/a\nb'");
    }
}
