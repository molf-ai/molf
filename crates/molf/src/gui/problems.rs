//! What is so with the configuration and with every daemon, in the
//! person's language (C3, D157, D330).
//!
//! One function puts every condition into words — the window's own files'
//! and each host's — and every place that shows them reads its output: the
//! badge, the Problems dialog, the Status line under a setting, the dot in
//! the settings window's sidebar. A new kind of condition is a branch here
//! and a message in the catalogue; no place has to learn it.
//!
//! What a button may do is decided here too, once, when a condition is put
//! into words ([`Fix`]): a daemon's condition can only name its own
//! `daemon.json` and itself, so no daemon — least of all one of another
//! machine — can make this window write its own `settings.json` or run a
//! command of its choosing.
//!
//! Every kind of problem is its own whole message; the facts go into its
//! slots, never a ready-made phrase (L5). The only untranslated text is a
//! `detail` quoted from a parser or from the system.

use std::{cell::RefCell, collections::HashSet, rc::Rc};

use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{AnyElement, App, Hsla, SharedString, Window, div, prelude::*};
use molf_proto::{Condition, ConditionKind, ConfigProblem, FilePlace, Level, Remedy, SetLabel};
use molf_settings::{
    ApplyError, Problem, ProblemKind,
    problem::{ArgumentError, ContextError, KeystrokeError},
};

use crate::gui::{
    assets::Glyph,
    scale::scaled_px,
    shell::{self, Shell, config::FileToOpen},
    table::{HostId, LOCAL},
};
use crate::t;

/// A file of settings, as the window opens and edits them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigFile {
    Settings,
    Keymap,
    /// `daemon.json` of the host the condition or the page is about.
    Daemon,
}

/// The setting a condition is about, in the window's terms: a daemon's
/// condition is about its `daemon.json`, always (`molf_proto::About`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub file: ConfigFile,
    /// The path of the key, as an edit writes it.
    pub key: Vec<String>,
    pub place: Option<FilePlace>,
}

impl About {
    fn of_daemon(about: &molf_proto::About) -> Self {
        Self { file: ConfigFile::Daemon, key: about.key.clone(), place: about.place }
    }
}

/// What a remedy's button does, resolved when its condition is put into
/// words: every target is already fixed — which file, which host — so a
/// click cannot reach anything the condition's own source does not own.
#[derive(Debug, Clone, PartialEq)]
pub enum Fix {
    OpenFile(FileToOpen),
    /// The settings window on the condition's own setting.
    ShowSetting,
    /// A value written into `daemon.json` of `host`, by its daemon.
    SetDaemon {
        host: HostId,
        key: Vec<String>,
        value: Option<serde_json::Value>,
        label: SetLabel,
    },
    /// This machine's daemon asked to open its keyring.
    UnlockKeyring,
    /// The same, where opening makes a keyring: only the label differs.
    CreateKeyring,
    /// The condition of `host`'s daemon not said again (D337).
    Dismiss {
        host: HostId,
        kind: ConditionKind,
    },
}

/// The command whose name and whose `Need::Here` the unlock button has.
const UNLOCK: &str = "daemon::UnlockKeyring";

impl Fix {
    /// What a remedy a daemon sent means on this window, for that daemon.
    /// The one place a remedy of the wire becomes an action — and where a
    /// command for the daemon's own machine (`Need::Here`) is left out for
    /// another host: its password window would open on a screen nobody
    /// here sees (D330).
    fn of_daemon(host: HostId, kind: &ConditionKind, remedy: &Remedy) -> Option<Self> {
        Some(match remedy {
            Remedy::OpenFile => Fix::OpenFile(FileToOpen::Daemon(host)),
            Remedy::ShowSetting => Fix::ShowSetting,
            Remedy::Set { key, value, label } => {
                Fix::SetDaemon { host, key: key.clone(), value: value.clone(), label: *label }
            }
            Remedy::UnlockKeyring | Remedy::CreateKeyring => {
                let here_only =
                    molf_keymap::command(UNLOCK).is_none_or(|spec| spec.requires.contains(&molf_keymap::Need::Here));
                if here_only && host != LOCAL {
                    return None;
                }
                if *remedy == Remedy::CreateKeyring { Fix::CreateKeyring } else { Fix::UnlockKeyring }
            }
            Remedy::Dismiss => Fix::Dismiss { host, kind: kind.clone() },
        })
    }
}

/// A condition as the places show it: put into words once, here.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    /// Whose: a host's daemon, or `None` for the window's own files.
    pub host: Option<HostId>,
    pub level: Level,
    /// Where: `settings.json:3:5`, `rednite: daemon.json:4:3`, `Sessions`.
    pub place: String,
    pub message: String,
    /// The system's or the parser's own words, for "details".
    pub detail: Option<String>,
    pub about: Option<About>,
    /// What can be done from here, the main one first.
    pub remedies: Vec<Fix>,
}

impl Shown {
    /// Whether this is about the setting at `key` of `file` on `host`'s
    /// pages (`None`: the window's own).
    pub fn is_about(&self, host: Option<HostId>, file: ConfigFile, key: &[&str]) -> bool {
        self.host == host && self.about.as_ref().is_some_and(|about| about.file == file && about.key == key)
    }

    /// Whether the badge and the Problems dialog show it: a fact (`Info`)
    /// is said only beside its own setting (D330).
    pub fn is_listed(&self) -> bool {
        self.level >= Level::Attention
    }
}

/// Every condition there is now — the window's own files first, then each
/// host's in the order of the hosts — errors before warnings.
pub fn shown(shell: &Shell) -> Vec<Shown> {
    let mut all: Vec<Shown> = shell.config_problems().iter().map(window_problem).collect();
    // Every host's, not only the one the settings window is about: the
    // list beside shows all their sessions (D211), and a broken file of
    // any of them is this window's business. With several hosts the place
    // names whose (D258).
    for host in shell.hosts() {
        let name = shell.daemon_named(host);
        all.extend(shell.daemon_conditions_of(host).iter().map(|condition| {
            let mut shown = daemon_condition(host, condition);
            if let Some(name) = &name {
                shown.place = t!("problem-place-on", host = name.as_str(), place = shown.place);
            }
            shown
        }));
    }
    // Stable: within a level, the order of the sources stays.
    all.sort_by_key(|shown| std::cmp::Reverse(shown.level));
    all
}

/// The worst level among what the badge counts; `None` when it shows
/// nothing.
pub fn worst(all: &[Shown]) -> Option<Level> {
    all.iter().filter(|shown| shown.is_listed()).map(|shown| shown.level).max()
}

/// A problem of the window's own `settings.json` or `keymap.json`. The
/// window is their source, so their level is said here — by the kind, as
/// the daemon says it for `daemon.json`.
fn window_problem(problem: &Problem) -> Shown {
    use molf_settings::Document as _;
    // A built-in layer is nothing of the person's to open.
    let file = if problem.file == molf_settings::GuiSettings::FILE_NAME {
        Some(ConfigFile::Settings)
    } else if problem.file == molf_keymap::USER_FILE {
        Some(ConfigFile::Keymap)
    } else {
        None
    };
    let key = match &problem.kind {
        ProblemKind::UnknownKey { key, .. } | ProblemKind::Renamed { key, .. } | ProblemKind::BadValue { key, .. } => {
            key.split('.').map(str::to_string).collect()
        }
        _ => Vec::new(),
    };
    let about = file.map(|file| About {
        file,
        key,
        place: problem.place.map(|place| FilePlace { line: place.line, column: place.column }),
    });
    Shown {
        host: None,
        level: if problem.kind.stops_the_file() { Level::Error } else { Level::Attention },
        place: place(problem),
        message: message(&problem.kind),
        detail: None,
        // One button, Open file (D330).
        remedies: match file {
            Some(ConfigFile::Settings) => vec![Fix::OpenFile(FileToOpen::Settings)],
            Some(ConfigFile::Keymap) => vec![Fix::OpenFile(FileToOpen::Keymap)],
            _ => Vec::new(),
        },
        about,
    }
}

/// A condition a daemon said, with its words.
fn daemon_condition(host: HostId, condition: &Condition) -> Shown {
    let (place, message, detail) = match &condition.kind {
        ConditionKind::NetListen { listen, detail } => (listen.clone(), t!("daemon-net-listen"), Some(detail.clone())),
        ConditionKind::NetIdentity { path, detail } => {
            (path.display(), t!("daemon-net-identity"), Some(detail.clone()))
        }
        &ConditionKind::NewerSessions { count } => {
            (t!("daemon-newer-sessions-place"), t!("daemon-newer-sessions", count = count), None)
        }
        ConditionKind::Config { problem } => {
            let place = match condition.about.as_ref().and_then(|about| about.place) {
                Some(place) => {
                    t!("config-problem-place", file = DAEMON_FILE, line = place.line, column = place.column)
                }
                None => t!("config-problem-file", file = DAEMON_FILE),
            };
            (place, message(&config_kind(problem)), None)
        }
        ConditionKind::HistoryNoKeyring => (t!("problem-place-history"), t!("condition-history-no-keyring"), None),
        ConditionKind::HistoryLostNoKeyring => {
            (t!("problem-place-history"), t!("condition-history-lost-no-keyring"), None)
        }
        ConditionKind::HistoryKeyringLocked => {
            (t!("problem-place-history"), t!("condition-history-keyring-locked"), None)
        }
        ConditionKind::HistoryKeyringFailed { detail } => {
            (t!("problem-place-history"), t!("condition-history-keyring-failed"), Some(detail.clone()))
        }
        ConditionKind::HistoryKeyringSilent => {
            (t!("problem-place-history"), t!("condition-history-keyring-silent"), None)
        }
        ConditionKind::HistoryKeyUnusable => (t!("problem-place-history"), t!("condition-history-key-unusable"), None),
        ConditionKind::HistoryNotWritten { detail } => {
            (t!("problem-place-history"), t!("condition-history-not-written"), Some(detail.clone()))
        }
    };
    Shown {
        host: Some(host),
        level: condition.level,
        place,
        message,
        detail: detail.filter(|detail| !detail.is_empty()),
        about: condition.about.as_ref().map(About::of_daemon),
        remedies: condition
            .remedies
            .iter()
            .filter_map(|remedy| Fix::of_daemon(host, &condition.kind, remedy))
            .collect(),
    }
}

const DAEMON_FILE: &str = "daemon.json";

/// The wire's kind as the configuration's own, so that one sentence per
/// kind serves `daemon.json` and the window's files alike.
fn config_kind(problem: &ConfigProblem) -> ProblemKind {
    match problem.clone() {
        ConfigProblem::Read { detail } => ProblemKind::Read { detail },
        ConfigProblem::Syntax { detail } => ProblemKind::Syntax { detail },
        ConfigProblem::NotAnObject => ProblemKind::NotAnObject,
        ConfigProblem::UnknownKey { key, near } => ProblemKind::UnknownKey { key, near },
        ConfigProblem::Renamed { key, now } => ProblemKind::Renamed { key, now },
        ConfigProblem::BadValue { key, detail } => ProblemKind::BadValue { key, detail },
        ConfigProblem::Unrepairable => ProblemKind::Unrepairable,
    }
}

/// What a remedy's button says: by its kind, or the command's own name.
pub fn remedy_label(fix: &Fix) -> String {
    match fix {
        Fix::OpenFile(_) => t!("remedy-open-file"),
        Fix::ShowSetting => t!("remedy-show-setting"),
        Fix::SetDaemon { label: SetLabel::TurnOff, .. } => t!("remedy-turn-off"),
        Fix::UnlockKeyring => molf_keymap::command(UNLOCK)
            .and_then(|spec| spec.invocations().into_iter().next().map(|invocation| invocation.label))
            .map(crate::i18n::label)
            .unwrap_or_else(|| UNLOCK.to_string()),
        Fix::CreateKeyring => t!("remedy-create-keyring"),
        Fix::Dismiss { .. } => t!("remedy-dismiss"),
    }
}

/// Where: `settings.json:3:5`, or the file alone.
pub fn place(problem: &Problem) -> String {
    let file = problem.file;
    match problem.place {
        Some(place) => t!("config-problem-place", file = file, line = place.line, column = place.column),
        None => t!("config-problem-file", file = file),
    }
}

/// What, as a sentence.
pub fn message(kind: &ProblemKind) -> String {
    match kind {
        ProblemKind::Read { detail } => t!("config-read", detail = detail.as_str()),
        ProblemKind::Syntax { detail } => t!("config-syntax", detail = detail.as_str()),
        ProblemKind::NotAnObject => t!("config-not-an-object"),
        ProblemKind::UnknownKey { key, near: None } => t!("config-unknown-key", key = key.as_str()),
        ProblemKind::UnknownKey { key, near: Some(near) } => {
            t!("config-unknown-key-near", key = key.as_str(), near = near.as_str())
        }
        ProblemKind::Renamed { key, now } => t!("config-renamed", key = key.as_str(), now = now.as_str()),
        ProblemKind::BadValue { key, detail } => t!("config-bad-value", key = key.as_str(), detail = detail.as_str()),
        ProblemKind::Unrepairable => t!("config-unrepairable"),
        ProblemKind::UnknownKeymapField { field } => t!("keymap-unknown-field", field = field.as_str()),
        ProblemKind::SectionsNotAnArray => t!("keymap-sections-not-an-array"),
        ProblemKind::SectionNotAnObject => t!("keymap-section-not-an-object"),
        ProblemKind::UnknownSectionField { field } => t!("keymap-unknown-section-field", field = field.as_str()),
        ProblemKind::ContextNotAString => t!("keymap-context-not-a-string"),
        ProblemKind::RowsNotAnObject => t!("keymap-rows-not-an-object"),
        ProblemKind::BadBinding => t!("keymap-bad-binding"),
        ProblemKind::BadContext { error } => match error {
            ContextError::Unexpected { character } => {
                t!("keymap-context-unexpected", character = character.to_string())
            }
            ContextError::Truncated => t!("keymap-context-truncated"),
            ContextError::Unclosed => t!("keymap-context-unclosed"),
        },
        ProblemKind::UnknownContext { name, near } => {
            t!("keymap-unknown-context", name = name.as_str(), near = near.as_str())
        }
        ProblemKind::UnknownCommand { name, near: None } => t!("keymap-unknown-command", name = name.as_str()),
        ProblemKind::UnknownCommand { name, near: Some(near) } => {
            t!("keymap-unknown-command-near", name = name.as_str(), near = near.as_str())
        }
        ProblemKind::BadArgument { command, error } => argument(command, error),
        ProblemKind::BadKeystroke { written, error } => {
            let written = written.as_str();
            match error {
                KeystrokeError::Empty => t!("keymap-keystroke-empty"),
                KeystrokeError::NotAModifier { modifier } => {
                    t!("keymap-keystroke-not-a-modifier", written = written, modifier = modifier.as_str())
                }
                KeystrokeError::NoKey => t!("keymap-keystroke-no-key", written = written),
                KeystrokeError::NotAKey { key } => {
                    t!("keymap-keystroke-not-a-key", written = written, key = key.as_str())
                }
            }
        }
        ProblemKind::BoundTwice { keystrokes, winner, loser } => {
            t!("keymap-bound-twice", keystrokes = keystrokes.as_str(), winner = winner.as_str(), loser = loser.as_str())
        }
        ProblemKind::Refused { detail } => t!("keymap-refused", detail = detail.as_str()),
    }
}

/// A whole sentence per cause and per "the argument" or "a field of it":
/// the two are phrased differently, not one sentence with a word swapped.
fn argument(command: &str, error: &ArgumentError) -> String {
    match error {
        ArgumentError::Unexpected => t!("keymap-argument-unexpected", command = command),
        ArgumentError::Missing { example } => {
            t!("keymap-argument-missing", command = command, example = example.as_str())
        }
        ArgumentError::NotAnObject { example } => {
            t!("keymap-argument-not-an-object", command = command, example = example.as_str())
        }
        ArgumentError::MissingField { field } => {
            t!("keymap-argument-missing-field", command = command, field = field.as_str())
        }
        ArgumentError::UnknownField { field } => {
            t!("keymap-argument-unknown-field", command = command, field = field.as_str())
        }
        ArgumentError::NotANumber { field: None } => t!("keymap-argument-not-a-number", command = command),
        ArgumentError::NotANumber { field: Some(field) } => {
            t!("keymap-field-not-a-number", command = command, field = field.as_str())
        }
        ArgumentError::NotAString { field: None } => t!("keymap-argument-not-a-string", command = command),
        ArgumentError::NotAString { field: Some(field) } => {
            t!("keymap-field-not-a-string", command = command, field = field.as_str())
        }
        ArgumentError::NotAChoice { field: None, choices } => {
            t!("keymap-argument-not-a-choice", command = command, choices = choices.as_str())
        }
        ArgumentError::NotAChoice { field: Some(field), choices } => {
            t!("keymap-field-not-a-choice", command = command, field = field.as_str(), choices = choices.as_str())
        }
    }
}

/// Why the menu's change did not reach `settings.json` (S10: never shown as
/// saved).
pub fn not_saved(error: &ApplyError) -> String {
    match error {
        ApplyError::Conflict(_) => t!("settings-not-saved-conflict"),
        ApplyError::Broken(_) => t!("settings-not-saved-broken"),
        ApplyError::NotAnObject { key } => t!("settings-not-saved-not-an-object", key = key.as_str()),
        ApplyError::Io(error) => t!("settings-not-saved-io", detail = error.to_string()),
    }
}

// ---------------------------------------------------------------- showing

/// The colour of a level, from the theme on screen (D157).
pub fn level_color(level: Level, cx: &App) -> Hsla {
    let theme = cx.theme();
    match level {
        Level::Error => theme.danger,
        Level::Attention => theme.warning,
        Level::Done => theme.success,
        Level::Info => theme.muted_foreground,
    }
}

/// The buttons of a condition's remedies, the main one first (D330).
/// `id` keeps them apart among other conditions' buttons; beside its own
/// setting a condition shows no "show the setting": the person is there.
pub fn remedy_buttons(shown: &Shown, id: &str, at_setting: bool) -> Vec<AnyElement> {
    shown
        .remedies
        .iter()
        .filter(|fix| !(at_setting && **fix == Fix::ShowSetting))
        .enumerate()
        .map(|(index, fix)| {
            let selector = format!("{id}-remedy-{index}");
            let (host, about, fix) = (shown.host, shown.about.clone(), fix.clone());
            let button = Button::new(SharedString::from(selector.clone()))
                .label(SharedString::from(remedy_label(&fix)))
                .small()
                .when(index > 0, |button| button.ghost())
                .on_click(move |_, window, cx| {
                    carry_out(host, about.clone(), fix.clone(), cx);
                    // From the dialog the person goes where the button
                    // points; beside a setting they stay.
                    if !at_setting {
                        window.close_dialog(cx);
                    }
                });
            div().flex_none().debug_selector(move || selector.clone()).child(button).into_any_element()
        })
        .collect()
}

/// What a remedy's click does: the file opened, the setting shown, a value
/// written, the keyring unlocked — each where the condition came from,
/// fixed when it was put into words.
pub fn carry_out(host: Option<HostId>, about: Option<About>, fix: Fix, cx: &mut App) {
    match fix {
        Fix::OpenFile(file) => shell::later(cx, move |shell, cx| {
            let window = shell.active_window();
            shell.open_config_file(file, window, cx);
        }),
        Fix::ShowSetting => {
            if let Some(about) = about {
                crate::gui::settings::show(about, host, cx);
            }
        }
        Fix::SetDaemon { host, key, value, .. } => shell::later(cx, move |shell, cx| {
            shell.edit_daemon_on(host, vec![molf_proto::SettingEdit { path: key, value }], cx)
        }),
        Fix::UnlockKeyring | Fix::CreateKeyring => shell::later(cx, |shell, cx| shell.unlock_keyring(cx)),
        Fix::Dismiss { host, kind } => {
            shell::later(cx, move |shell, cx| shell.call(host, molf_proto::Call::DismissCondition { kind }, cx))
        }
    }
}

/// The Problems dialog (C3, D330): a block per condition — its level, its
/// place, what is so, the system's words under "Details", and what can be
/// done. Read from the shell every time it draws: a condition that goes
/// while the dialog is open leaves it at once.
pub fn open_dialog(window: &mut Window, cx: &mut App) {
    let open: Rc<RefCell<HashSet<usize>>> = Rc::default();
    window.open_dialog(cx, move |dialog, window, cx| {
        let all: Vec<Shown> = shown(shell::shell(cx).read(cx)).into_iter().filter(Shown::is_listed).collect();
        let mono: SharedString = shell::shell(cx).read(cx).settings().terminal.font_family.clone().into();
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let rows = all.iter().enumerate().map(|(index, shown)| {
            let id = format!("problem-{index}");
            let expanded = open.borrow().contains(&index);
            let toggle = shown.detail.as_ref().map(|_| {
                let open = open.clone();
                let selector = format!("{id}-details");
                let button = Button::new(SharedString::from(selector.clone()))
                    .label(SharedString::from(if expanded {
                        t!("problem-details-hide")
                    } else {
                        t!("problem-details")
                    }))
                    .ghost()
                    .xsmall()
                    .on_click(move |_, window, _| {
                        let mut open = open.borrow_mut();
                        if !open.remove(&index) {
                            open.insert(index);
                        }
                        window.refresh();
                    });
                div().debug_selector(move || selector.clone()).child(button)
            });
            let buttons = remedy_buttons(shown, &id, false);
            let selector = id.clone();
            v_flex()
                .debug_selector(move || selector.clone())
                .gap_1()
                .py_2()
                .when(index > 0, |this| this.border_t_1().border_color(border))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(Icon::new(Glyph::Alert).size_4().text_color(level_color(shown.level, cx)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(mono.clone())
                                .text_xs()
                                .text_color(muted)
                                .child(SharedString::from(shown.place.clone())),
                        ),
                )
                .child(div().text_sm().child(SharedString::from(shown.message.clone())))
                .children(shown.detail.as_ref().filter(|_| expanded).map(|detail| {
                    div()
                        .font_family(mono.clone())
                        .text_xs()
                        .text_color(muted)
                        .child(SharedString::from(detail.clone()))
                }))
                .when(toggle.is_some() || !buttons.is_empty(), |this| {
                    this.child(h_flex().gap_2().items_center().children(toggle).child(div().flex_1()).children(buttons))
                })
        });
        dialog
            .title(SharedString::from(t!("config-problems-title")))
            .w(scaled_px(460., window))
            .child(v_flex().children(rows))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D157: a file not applied is red; a key passed over is a warning.
    #[test]
    fn a_file_not_applied_is_an_error_and_a_key_passed_over_a_warning() {
        let problem = |kind| Problem { file: "settings.json", place: None, kind };
        assert_eq!(window_problem(&problem(ProblemKind::Syntax { detail: String::new() })).level, Level::Error);
        let unknown = window_problem(&problem(ProblemKind::UnknownKey { key: "terminal.x".into(), near: None }));
        assert_eq!(unknown.level, Level::Attention);
        assert_eq!(unknown.about.map(|about| about.key), Some(vec!["terminal".to_string(), "x".to_string()]));
        assert_eq!(unknown.remedies, [Fix::OpenFile(FileToOpen::Settings)]);
        let built_in = Problem { file: "default-linux.json", place: None, kind: ProblemKind::BadBinding };
        assert_eq!(window_problem(&built_in).remedies, [], "nothing of the person's to open");
    }

    /// D330: a command for the daemon's own machine is not offered for
    /// another host; the rest are, each bound to the host it came from.
    #[test]
    fn unlocking_is_offered_only_for_this_machine_and_the_rest_act_on_their_host() {
        let turn_off = Remedy::Set {
            key: vec!["sessions".into(), "keep_output".into()],
            value: Some(false.into()),
            label: SetLabel::TurnOff,
        };
        let condition = Condition {
            kind: ConditionKind::HistoryKeyringLocked,
            level: Level::Attention,
            about: None,
            remedies: vec![Remedy::UnlockKeyring, Remedy::ShowSetting, turn_off, Remedy::OpenFile],
        };
        let set = |host| Fix::SetDaemon {
            host,
            key: vec!["sessions".into(), "keep_output".into()],
            value: Some(false.into()),
            label: SetLabel::TurnOff,
        };
        assert_eq!(
            daemon_condition(LOCAL, &condition).remedies,
            [Fix::UnlockKeyring, Fix::ShowSetting, set(LOCAL), Fix::OpenFile(FileToOpen::Daemon(LOCAL))]
        );
        assert_eq!(
            daemon_condition(1, &condition).remedies,
            [Fix::ShowSetting, set(1), Fix::OpenFile(FileToOpen::Daemon(1))]
        );
    }

    /// Whatever a daemon says, its condition is about its own daemon.json:
    /// the wire has no way to name the window's settings.json.
    #[test]
    fn a_daemons_condition_is_about_its_own_file() {
        let condition = Condition {
            kind: ConditionKind::HistoryNoKeyring,
            level: Level::Attention,
            about: Some(molf_proto::About { key: vec!["appearance".into(), "theme".into()], place: None }),
            remedies: vec![Remedy::Set {
                key: vec!["appearance".into(), "theme".into()],
                value: None,
                label: SetLabel::TurnOff,
            }],
        };
        let shown = daemon_condition(1, &condition);
        assert_eq!(shown.about.map(|about| about.file), Some(ConfigFile::Daemon));
        assert!(matches!(shown.remedies.as_slice(), [Fix::SetDaemon { host: 1, .. }]));
    }

    /// The system's words go to "details", not into the sentence.
    #[test]
    fn a_ports_reason_is_its_detail() {
        let condition = Condition {
            kind: ConditionKind::NetListen { listen: "wlan0:7600".into(), detail: "port taken".into() },
            level: Level::Attention,
            about: None,
            remedies: Vec::new(),
        };
        let shown = daemon_condition(LOCAL, &condition);
        assert_eq!(shown.place, "wlan0:7600");
        assert_eq!(shown.detail.as_deref(), Some("port taken"));
        assert!(!shown.message.contains("port taken"), "{}", shown.message);
    }

    /// D250: an old section names its new name, whole, in the window's
    /// words.
    #[test]
    fn a_renamed_section_says_its_new_name() {
        let said = message(&ProblemKind::Renamed { key: "remote".into(), now: "net".into() });
        assert!(said.contains("remote") && said.contains("net"), "{said}");
    }
}
