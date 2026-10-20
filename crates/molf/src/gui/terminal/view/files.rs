//! Files dropped on a terminal or pasted into it (D451): what reaches the
//! program is their paths, the way every terminal hands a dropped file to
//! its shell. A session on this machine is handed the paths here. A session
//! of another host is handed paths there: each file goes to that host
//! first, the way the chat's pictures go (D364), and once all of them are
//! there their paths are pasted — or nothing is, and the person is told
//! why. A picture on the clipboard has no path anywhere: it goes to the
//! session's daemon, this machine's too, and the path it gets is pasted,
//! which Claude Code turns into `[Image #N]` (D365).

#[cfg(test)]
use std::cell::RefCell;
use std::{collections::VecDeque, path::PathBuf, sync::Arc};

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
    Path(PathBuf),
    /// A picture from the clipboard, as it was there.
    Picture(Vec<u8>),
}

/// The batch on its way, and how far it is.
struct Sending {
    /// Where it goes, by name; `None` for this machine's daemon, which
    /// takes a picture in no time worth showing.
    host: Option<String>,
    sent: u64,
    size: u64,
    _task: Task<()>,
}

/// A file made ready to go: named, measured, a picture made a kind the
/// agent takes.
struct Ready {
    name: String,
    size: u64,
    /// `None` for a file still to be read.
    bytes: Option<Vec<u8>>,
    path: PathBuf,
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
        let Some(item) = cx.read_from_clipboard() else { return };
        // Files first: a Mac's clipboard carries a copied file's name as
        // text beside it, and the name alone is no use to a program.
        let paths: Vec<PathBuf> = item
            .entries()
            .iter()
            .flat_map(|entry| match entry {
                ClipboardEntry::ExternalPaths(paths) => paths.paths().to_vec(),
                _ => Vec::new(),
            })
            .collect();
        if !paths.is_empty() {
            return self.hand_over(paths, window, cx);
        }
        if let Some(text) = item.text() {
            return self.paste_text(text, window, cx);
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
        self.enqueue(paths.into_iter().map(File::Path).collect(), cx);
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
        let Some(Batch { files, incarnation }) = self.files.waiting.pop_front() else { return };
        let (host, session, far) = (self.host, self.session, self.far_host(cx));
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
        let host = sending.host.as_deref()?;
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

/// One batch to `host`, a file at a time: the words to paste, or what to
/// say instead. A file larger than the daemon takes, a folder or one that
/// cannot be read stops the batch before anything leaves.
async fn send_batch(
    view: WeakEntity<TerminalView>,
    host: HostId,
    session: SessionId,
    far: Option<String>,
    files: Vec<File>,
    cx: &mut AsyncApp,
) -> Result<String, String> {
    let ready = {
        let far = far.clone();
        cx.background_executor().spawn(async move { ready(files, far.as_deref()) }).await?
    };
    let size = ready.iter().map(|file| file.size).sum();
    let _ = view.update(cx, |view, cx| view.progress(None, Some(size), cx));
    let mut words = Vec::with_capacity(ready.len());
    let mut before = 0;
    for Ready { name, size, bytes, path } in ready {
        let picture = bytes.is_some();
        let bytes = match bytes {
            Some(bytes) => bytes,
            None => cx
                .background_executor()
                .spawn(async move { std::fs::read(&path) })
                .await
                .map_err(|_| t!("terminal-upload-unreadable", name = name.as_str()))?,
        };
        let progress = view.clone();
        let sent = upload::send(host, session, name.clone(), Arc::new(bytes), cx, move |sent, cx| {
            let _ = progress.update(cx, |view, cx| view.progress(Some(before + sent), None, cx));
        })
        .await;
        let path = sent.map_err(|error| {
            tracing::warn!(host, session = session.0, "not uploaded: {error}");
            let reason = crate::errors::describe(&error);
            match (&far, picture) {
                (Some(host), false) => {
                    t!("terminal-upload-failed", name = name.as_str(), host = host.as_str(), reason = reason.as_str())
                }
                (Some(host), true) => {
                    t!("terminal-upload-picture-failed", host = host.as_str(), reason = reason.as_str())
                }
                (None, _) => t!("terminal-upload-picture-failed-here", reason = reason.as_str()),
            }
        })?;
        before += size;
        words.push(shell_word(&path.display()));
    }
    Ok(words.join(" "))
}

/// Off the main thread: each file measured, each picture made a kind the
/// agent takes; the first that cannot go says why for all of them.
fn ready(files: Vec<File>, far: Option<&str>) -> Result<Vec<Ready>, String> {
    if files.len() > MOST {
        return Err(t!("terminal-upload-too-many", most = MOST));
    }
    let megabytes = (UPLOAD_MAX >> 20).to_string();
    files
        .into_iter()
        .map(|file| match file {
            File::Path(path) => {
                let name = path
                    .file_name()
                    .map_or_else(|| path.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned());
                let meta =
                    std::fs::metadata(&path).map_err(|_| t!("terminal-upload-unreadable", name = name.as_str()))?;
                if meta.is_dir() {
                    return Err(t!("terminal-upload-folder", name = name.as_str(), host = far.unwrap_or_default()));
                }
                // Its size first: a film dropped by mistake is not read.
                if meta.len() > UPLOAD_MAX {
                    return Err(t!("terminal-upload-too-large", name = name.as_str(), megabytes = megabytes.as_str()));
                }
                Ok(Ready { name, size: meta.len(), bytes: None, path })
            }
            File::Picture(bytes) => {
                let bytes = pictures::for_agent(bytes).ok_or_else(|| t!("chat-picture-unreadable"))?;
                if bytes.len() as u64 > UPLOAD_MAX {
                    return Err(t!("chat-picture-too-large", megabytes = megabytes.as_str()));
                }
                // The daemon names a picture by its bytes; this is only
                // what it would be called without them.
                let name = "clipboard.png".to_string();
                Ok(Ready { name, size: bytes.len() as u64, bytes: Some(bytes), path: PathBuf::new() })
            }
        })
        .collect()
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
    use super::shell_word;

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
