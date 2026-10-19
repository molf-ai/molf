//! The sound of a note (S11, D380): which file a setting names, at most one
//! sound a second, and how this process plays it — `NSSound` on a Mac,
//! `pw-play` or `paplay` on Linux, nothing on Windows, where the notification
//! keeps its own sound behaviour (WIN17).
//!
//! Played here rather than asked of the note: GPUI posts a Mac's note
//! without a sound and has no way to ask for one, a freedesktop server
//! plays only its own theme's, and neither takes a volume. A sound played
//! here is also heard when the desktop shows no note at all — a build
//! outside an app bundle, notifications turned off for flof.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use molf_core::attention::Ask;
use molf_settings::gui::{Sound, Sounds as Chosen};

/// Whether the desktop's note plays the desktop's notification sound by
/// itself: a freedesktop server does, unless told `suppress-sound`; GPUI
/// posts a Mac's note without one, so the desktop's own is played here
/// instead (`Speaker::desktop`). Windows bypasses this player (`PLAYS`).
pub const BANNER_SOUNDS: bool = cfg!(target_os = "linux");

/// Whether a named sound or a file plays here at all. On Windows they do
/// not (WIN17), and the settings window offers neither.
pub const PLAYS: bool = cfg!(not(windows));

/// The sound chosen for what an agent asks.
pub fn chosen(sounds: &Chosen, ask: Ask) -> &Sound {
    match ask {
        Ask::Done => &sounds.done,
        Ask::Waiting => &sounds.waiting,
    }
}

/// What a sound setting comes to here, now.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    Nothing,
    /// The desktop's own notification sound.
    Desktop,
    File(PathBuf),
}

/// A sound that is not there: its name, or its file as read.
#[derive(Debug, Clone, PartialEq)]
pub enum Missing {
    Name(String),
    File(PathBuf),
}

/// The system's sounds: the folders their files are in, the person's
/// first, so a sound of theirs wins over the system's of the same name — the
/// order `NSSound` searches in too.
#[derive(Debug, Clone)]
pub struct Library {
    folders: Vec<PathBuf>,
    home: Option<PathBuf>,
}

impl Library {
    #[cfg(test)]
    pub fn new(folders: Vec<PathBuf>, home: Option<PathBuf>) -> Library {
        Library { folders, home }
    }

    /// This system's: `~/Library/Sounds`, `/Library/Sounds` and
    /// `/System/Library/Sounds` on a Mac; the freedesktop theme in the XDG
    /// data folders on Linux, the theme every desktop's own falls back to;
    /// none on Windows.
    pub fn of_system(home: Option<&Path>) -> Library {
        Library { folders: system_folders(home), home: home.map(Path::to_path_buf) }
    }

    /// Every sound by its name, as the settings window offers them: each
    /// once, the person's shadowing the system's, in alphabetical order.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for folder in &self.folders {
            for path in audio_files(folder) {
                let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else { continue };
                if !names.iter().any(|name| name.eq_ignore_ascii_case(stem)) {
                    names.push(stem.to_string());
                }
            }
        }
        names.sort_by_key(|name| name.to_lowercase());
        names
    }

    /// The file of the sound called `name`: by its name without the
    /// extension, in any case, or by its whole file name.
    pub fn find(&self, name: &str) -> Option<PathBuf> {
        self.folders.iter().find_map(|folder| {
            audio_files(folder).into_iter().find(|path| {
                let matches = |part: Option<&std::ffi::OsStr>| {
                    part.and_then(|part| part.to_str()).is_some_and(|part| part.eq_ignore_ascii_case(name))
                };
                matches(path.file_stem()) || matches(path.file_name())
            })
        })
    }

    /// A file's path as the settings say it, `~` for the home folder.
    pub fn expand(&self, path: &str) -> PathBuf {
        match (path.strip_prefix("~/"), &self.home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(path),
        }
    }

    /// What `sound` comes to: the file of a name or a path, if it is there.
    pub fn resolve(&self, sound: &Sound) -> Result<Heard, Missing> {
        match sound {
            Sound::None => Ok(Heard::Nothing),
            Sound::System => Ok(Heard::Desktop),
            Sound::Named(name) => self.find(name).map(Heard::File).ok_or_else(|| Missing::Name(name.clone())),
            Sound::File(path) => {
                let path = self.expand(path);
                if path.is_file() { Ok(Heard::File(path)) } else { Err(Missing::File(path)) }
            }
        }
    }
}

fn system_folders(home: Option<&Path>) -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut folders: Vec<PathBuf> = home.map(|home| home.join("Library/Sounds")).into_iter().collect();
        folders.extend(["/Library/Sounds", "/System/Library/Sounds"].map(PathBuf::from));
        folders
    }
    #[cfg(target_os = "linux")]
    {
        let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let data_home = set("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.map(|home| home.join(".local/share")));
        let data_dirs = set("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        data_home
            .into_iter()
            .chain(std::env::split_paths(&data_dirs))
            .map(|data| data.join("sounds/freedesktop/stereo"))
            .collect()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = home;
        Vec::new()
    }
}

/// The audio files right in `folder`; none when it is not there.
fn audio_files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.to_str().is_some_and(Sound::is_audio))
        .collect();
    // The order a folder lists in is the file system's; two files of one
    // name — `Ping.aiff` and `Ping.wav` — are taken the same way every time.
    files.sort();
    files
}

/// At most one sound a second (D380): agents of one plan that finish
/// together are one sound, not a burst. The first is heard at once; the
/// ones within a second of it are not, and do not move the second on.
#[derive(Debug, Default)]
pub struct Chime {
    last: Option<Instant>,
}

impl Chime {
    pub const APART: Duration = Duration::from_secs(1);

    /// Whether a note at `now` is heard.
    pub fn ring(&mut self, now: Instant) -> bool {
        if self.last.is_some_and(|last| now.saturating_duration_since(last) < Self::APART) {
            return false;
        }
        self.last = Some(now);
        true
    }
}

/// Where a sound goes: the platform's player, or a list the tests read.
pub trait Speaker {
    /// Plays `file` at `volume`, cutting off what this speaker played
    /// before; whether it could start.
    fn play(&self, file: &Path, volume: f32) -> bool;
    /// The desktop's own notification sound, where the note has none by
    /// itself (`BANNER_SOUNDS`).
    fn desktop(&self);
}

/// The window's sounds: what the system has, the second between two, and
/// the speaker. One per window process, in the shell.
pub struct Sounds {
    library: Library,
    chime: Chime,
    /// Sounds already said to be missing: once a run is enough.
    warned: HashSet<String>,
    speaker: Box<dyn Speaker>,
}

impl Sounds {
    pub fn new(library: Library, speaker: Box<dyn Speaker>) -> Sounds {
        Sounds { library, chime: Chime::default(), warned: HashSet::new(), speaker }
    }

    /// This system's sounds through this system's player.
    pub fn of_system(home: Option<&Path>) -> Sounds {
        Sounds::new(Library::of_system(home), Box::new(platform::Speaker::default()))
    }

    /// The system's sounds by name, read now: one added while flof runs is
    /// offered the next time the list opens.
    pub fn names(&self) -> Vec<String> {
        if PLAYS { self.library.names() } else { Vec::new() }
    }

    /// The sound of a note at `now`, unless one was heard less than a
    /// second ago. Whether the note itself should sound — the desktop's
    /// own, where it plays one by itself.
    pub fn ring(&mut self, sound: &Sound, volume: f32, now: Instant) -> bool {
        *sound != Sound::None && self.chime.ring(now) && self.play(sound, volume)
    }

    /// `sound` now, whatever played before: the settings window's ▶ and its
    /// test note. Whether the note should sound by itself. A sound that is
    /// not there, or does not play, is the desktop's own, said in the log
    /// once a run.
    pub fn play(&mut self, sound: &Sound, volume: f32) -> bool {
        // Windows leaves playback to the notification; names and paths
        // are not resolved there, so they cannot be reported as missing.
        if !PLAYS {
            return *sound != Sound::None;
        }
        let heard = match self.library.resolve(sound) {
            Ok(heard) => heard,
            Err(missing) => {
                if self.warned.insert(sound.as_str().to_string()) {
                    match missing {
                        Missing::Name(name) => tracing::warn!("no sound called {name}: the desktop's own plays"),
                        Missing::File(path) => {
                            tracing::warn!("sound file {} is not there: the desktop's own plays", path.display())
                        }
                    }
                }
                Heard::Desktop
            }
        };
        match heard {
            Heard::Nothing => false,
            Heard::Desktop => self.desktop(),
            Heard::File(path) => {
                if self.speaker.play(&path, volume) {
                    return false;
                }
                if self.warned.insert(path.display().to_string()) {
                    tracing::warn!("sound file {} does not play: the desktop's own instead", path.display());
                }
                self.desktop()
            }
        }
    }

    /// Whether the settings window's ▶ can play `sound`: not silence, and
    /// not the desktop's own where only the note plays that.
    pub fn can_preview(sound: &Sound) -> bool {
        PLAYS && !matches!(sound, Sound::None) && !(BANNER_SOUNDS && *sound == Sound::System)
    }

    fn desktop(&self) -> bool {
        if BANNER_SOUNDS {
            return true;
        }
        self.speaker.desktop();
        false
    }
}

/// What a speaker was asked to play, for the tests.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub enum Played {
    File(PathBuf, f32),
    Desktop,
}

/// A speaker that only writes down what it was asked to play.
#[cfg(test)]
#[derive(Default, Clone)]
pub struct Recorder(pub std::rc::Rc<std::cell::RefCell<Vec<Played>>>);

#[cfg(test)]
impl Speaker for Recorder {
    fn play(&self, file: &Path, volume: f32) -> bool {
        self.0.borrow_mut().push(Played::File(file.to_path_buf(), volume));
        true
    }

    fn desktop(&self) {
        self.0.borrow_mut().push(Played::Desktop);
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{cell::RefCell, path::Path};

    use objc2::{AnyThread as _, rc::Retained};
    use objc2_app_kit::{NSBeep, NSSound};
    use objc2_foundation::NSString;

    /// `NSSound`, on the main thread GPUI runs on. The sound playing is
    /// held here: one let go of while it plays may stop where it is.
    #[derive(Default)]
    pub struct Speaker {
        playing: RefCell<Option<Retained<NSSound>>>,
    }

    impl super::Speaker for Speaker {
        fn play(&self, file: &Path, volume: f32) -> bool {
            let path = NSString::from_str(&file.to_string_lossy());
            // By reference: the file is read as it plays, not copied in.
            let Some(sound) = NSSound::initWithContentsOfFile_byReference(NSSound::alloc(), &path, true) else {
                return false;
            };
            sound.setVolume(volume);
            if let Some(before) = self.playing.replace(Some(sound.clone())) {
                before.stop();
            }
            sound.play()
        }

        /// The alert sound the person chose in the system's settings, at
        /// the volume chosen there — what a note's default sound is on a
        /// Mac.
        fn desktop(&self) {
            NSBeep();
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::{
        io::ErrorKind,
        path::{Path, PathBuf},
        process::{Command, Stdio},
    };

    /// PipeWire's player, else PulseAudio's — which PipeWire answers to
    /// as well — whichever is installed, on a thread of its own that waits
    /// for it: a player that is slow to start must not hold the window.
    #[derive(Default)]
    pub struct Speaker;

    impl super::Speaker for Speaker {
        fn play(&self, file: &Path, volume: f32) -> bool {
            let file = file.to_path_buf();
            std::thread::Builder::new().name("sound".into()).spawn(move || play(file, volume)).is_ok()
        }

        /// Never asked: the note sounds by itself here (`BANNER_SOUNDS`).
        fn desktop(&self) {}
    }

    fn play(file: PathBuf, volume: f32) {
        let players = [
            ("pw-play", format!("--volume={volume:.3}")),
            // In 65536ths of full.
            ("paplay", format!("--volume={}", (volume * 65536.0).round() as u32)),
        ];
        for (player, volume) in players {
            let status = Command::new(player)
                .arg(volume)
                .arg(&file)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            match status {
                Ok(status) if status.success() => return,
                Ok(status) => return tracing::warn!("{player} did not play {}: {status}", file.display()),
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return tracing::warn!("{player} not started: {error}"),
            }
        }
        tracing::warn!("no sound player here: neither pw-play nor paplay");
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use std::path::Path;

    /// Windows plays nothing of flof's (WIN17): no file is ever handed here,
    /// and nothing is said to be missing.
    #[derive(Default)]
    pub struct Speaker;

    impl super::Speaker for Speaker {
        fn play(&self, _file: &Path, _volume: f32) -> bool {
            true
        }

        fn desktop(&self) {}
    }
}

/// A sound file, picked in the system's open panel: on a Mac one that offers
/// only the audio files `NSSound` plays; elsewhere GPUI's, which filters
/// nothing — the choice is checked when it comes back.
pub fn choose_file(prompt: String, cx: &gpui_kit::App) -> futures::future::LocalBoxFuture<'static, Option<PathBuf>> {
    use futures::FutureExt as _;
    #[cfg(target_os = "macos")]
    {
        let (sender, receiver) = futures::channel::oneshot::channel();
        // Out of the click that asked: the panel is AppKit's, opened from a
        // task as GPUI opens its own, not from inside the event.
        cx.foreground_executor().spawn(async move { open_panel(prompt, sender) }).detach();
        receiver.map(|picked| picked.ok().flatten()).boxed_local()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        picked
            .map(|picked| picked.ok().and_then(Result::ok).flatten().and_then(|paths| paths.into_iter().next()))
            .boxed_local()
    }
}

/// What `NSSound` plays, for the open panel; the settings take more
/// (`Sound::EXTENSIONS`), for the other systems' players.
#[cfg(target_os = "macos")]
const PANEL_TYPES: &[&str] = &["aiff", "aif", "aifc", "caf", "wav", "mp3", "m4a", "flac"];

#[cfg(target_os = "macos")]
fn open_panel(prompt: String, sender: futures::channel::oneshot::Sender<Option<PathBuf>>) {
    use std::cell::Cell;

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::{NSArray, NSString};

    let Some(mtm) = MainThreadMarker::new() else {
        return tracing::warn!("the sound panel asked for off the main thread");
    };
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&NSString::from_str(&prompt)));
    let types: Vec<_> = PANEL_TYPES.iter().map(|extension| NSString::from_str(extension)).collect();
    // By extension rather than by content type: the content types are
    // another crate (`objc2-uniform-type-identifiers`) for one list, and
    // the extensions are what the setting itself is checked by.
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&types)));
    let sender = Cell::new(Some(sender));
    let handler = RcBlock::new({
        let panel = panel.clone();
        move |response: NSModalResponse| {
            let Some(sender) = sender.take() else { return };
            let picked =
                (response == NSModalResponseOK).then(|| panel.URL()).flatten().and_then(|url| url.to_file_path());
            let _ = sender.send(picked);
        }
    });
    panel.beginWithCompletionHandler(&handler);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A person's folder and the system's, a sound of the same name in both.
    fn library() -> (tempfile::TempDir, Library) {
        let temp = tempfile::tempdir().unwrap();
        let (mine, system, home) = (temp.path().join("mine"), temp.path().join("system"), temp.path().join("home"));
        for folder in [&mine, &system, &home.join("Sounds")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        for file in
            [system.join("Glass.aiff"), system.join("Ping.aiff"), system.join("README.txt"), mine.join("Ping.wav")]
        {
            std::fs::write(file, b"RIFF").unwrap();
        }
        std::fs::write(home.join("Sounds/peon.wav"), b"RIFF").unwrap();
        let library = Library::new(vec![mine.clone(), system.clone(), temp.path().join("gone")], Some(home));
        (temp, library)
    }

    #[test]
    fn a_name_is_a_file_of_the_folders_the_persons_first() {
        let (temp, library) = library();
        assert_eq!(library.names(), ["Glass", "Ping"], "each once, no text file, a missing folder is none");
        assert_eq!(library.find("Ping"), Some(temp.path().join("mine/Ping.wav")));
        assert_eq!(library.find("glass"), Some(temp.path().join("system/Glass.aiff")), "in any case");
        assert_eq!(library.find("Glass.aiff"), Some(temp.path().join("system/Glass.aiff")), "or the whole name");
        assert_eq!(library.find("README"), None, "not an audio file");
        assert_eq!(
            library.resolve(&Sound::Named("Glass".into())),
            Ok(Heard::File(temp.path().join("system/Glass.aiff")))
        );
        assert_eq!(library.resolve(&Sound::Named("Hero".into())), Err(Missing::Name("Hero".into())));
        assert_eq!(library.resolve(&Sound::None), Ok(Heard::Nothing));
        assert_eq!(library.resolve(&Sound::System), Ok(Heard::Desktop));
    }

    #[test]
    fn a_file_is_its_path_from_home_and_must_be_there() {
        let (temp, library) = library();
        let peon = temp.path().join("home/Sounds/peon.wav");
        assert_eq!(library.resolve(&Sound::File("~/Sounds/peon.wav".into())), Ok(Heard::File(peon.clone())));
        let absolute = peon.display().to_string();
        assert_eq!(library.resolve(&Sound::File(absolute)), Ok(Heard::File(peon)));
        assert_eq!(
            library.resolve(&Sound::File("~/Sounds/gone.wav".into())),
            Err(Missing::File(temp.path().join("home/Sounds/gone.wav")))
        );
        // A folder by an audio name is not a sound.
        std::fs::create_dir_all(temp.path().join("home/odd.wav")).unwrap();
        assert!(library.resolve(&Sound::File("~/odd.wav".into())).is_err());
    }

    #[test]
    fn notes_within_a_second_of_one_heard_are_not() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut chime = Chime::default();
        assert!(chime.ring(at(0)));
        assert!(!chime.ring(at(300)), "three sessions done at once are one sound");
        assert!(!chime.ring(at(999)));
        assert!(chime.ring(at(1000)), "a second after the one heard, not after the last one rung");
        assert!(!chime.ring(at(1500)));
        assert!(chime.ring(at(5000)));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_missing_sound_plays_as_the_desktops_own() {
        let (temp, library) = library();
        let recorder = Recorder::default();
        let mut sounds = Sounds::new(library, Box::new(recorder.clone()));
        let start = Instant::now();

        assert!(!sounds.ring(&Sound::Named("Glass".into()), 0.5, start), "a sound of ours: the note is quiet");
        assert_eq!(recorder.0.borrow().as_slice(), [Played::File(temp.path().join("system/Glass.aiff"), 0.5)]);
        assert!(!sounds.ring(&Sound::Named("Ping".into()), 0.5, start + Duration::from_millis(200)));
        assert_eq!(recorder.0.borrow().len(), 1, "within the second: nothing");

        recorder.0.borrow_mut().clear();
        let banner = sounds.ring(&Sound::Named("Hero".into()), 0.5, start + Duration::from_secs(2));
        let missing = sounds.play(&Sound::File("~/Sounds/gone.wav".into()), 0.5);
        if BANNER_SOUNDS {
            assert!(banner && missing, "the note sounds by itself");
            assert!(recorder.0.borrow().is_empty());
        } else {
            assert!(!banner && !missing);
            assert_eq!(recorder.0.borrow().as_slice(), [Played::Desktop, Played::Desktop]);
        }
        assert_eq!(sounds.warned.len(), 2, "each said once");
        sounds.play(&Sound::Named("Hero".into()), 0.5);
        assert_eq!(sounds.warned.len(), 2);

        recorder.0.borrow_mut().clear();
        assert!(!sounds.play(&Sound::None, 0.5));
        assert!(recorder.0.borrow().is_empty(), "silence is silence");
    }

    #[cfg(not(windows))]
    #[test]
    fn a_silent_note_does_not_use_the_audible_notes_second() {
        let (temp, library) = library();
        let recorder = Recorder::default();
        let mut sounds = Sounds::new(library, Box::new(recorder.clone()));
        let start = Instant::now();
        let ping = Sound::Named("Ping".into());

        assert!(!sounds.ring(&Sound::None, 0.6, start));
        assert!(recorder.0.borrow().is_empty());
        sounds.ring(&ping, 0.6, start + Duration::from_millis(400));
        assert_eq!(recorder.0.borrow().as_slice(), [Played::File(temp.path().join("mine/Ping.wav"), 0.6)]);
        sounds.ring(&Sound::None, 0.6, start + Duration::from_millis(800));
        sounds.ring(&ping, 0.6, start + Duration::from_millis(1399));
        assert_eq!(recorder.0.borrow().len(), 1);
        sounds.ring(&ping, 0.6, start + Duration::from_millis(1400));
        assert_eq!(recorder.0.borrow().len(), 2);

        let mut sounds = Sounds::new(Library::new(Vec::new(), None), Box::new(recorder));
        sounds.ring(&Sound::None, 0.6, start);
        assert_eq!(sounds.ring(&Sound::System, 0.6, start + Duration::from_millis(400)), BANNER_SOUNDS);
        assert_eq!(sounds.chime.last, Some(start + Duration::from_millis(400)));
    }

    #[cfg(windows)]
    #[test]
    fn windows_leaves_sound_to_the_notification_without_resolving_files() {
        let recorder = Recorder::default();
        let mut sounds = Sounds::new(Library::new(Vec::new(), None), Box::new(recorder.clone()));
        for sound in [Sound::System, Sound::Named("Glass".into()), Sound::File("~/gone.wav".into())] {
            assert!(sounds.play(&sound, 0.6));
        }
        assert!(!sounds.play(&Sound::None, 0.6));
        assert!(sounds.warned.is_empty());
        assert!(recorder.0.borrow().is_empty());
    }
}
