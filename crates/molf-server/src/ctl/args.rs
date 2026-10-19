//! What `molf-server ctl …` was asked, read apart before any daemon is
//! spoken to: a typo is refused, never guessed at, so that a script does
//! not type into the wrong session.

use std::{path::PathBuf, time::Duration};

/// The directory flags every command of `molf-server` takes (`main.rs`).
const DIR_FLAGS: &[&str] = &["--config-dir", "--state-dir", "--runtime-dir"];

/// Flags followed by a value, of any command; which command takes which is
/// checked when the command is built.
const VALUED: &[&str] = &[
    "--lines",
    "--text",
    "--delay-ms",
    "--cwd",
    "--name",
    "--command",
    "--cols",
    "--rows",
    "--until",
    "--timeout",
    "--quiet-ms",
    "--transcript",
    "--wait",
    "--repo",
    "--branch",
    "--base",
    "--token-file",
    "--base-url",
    "--kind",
];
const SWITCHES: &[&str] = &["--json", "--no-enter", "--type", "--help", "--queue", "--prepare"];

/// The size a session started from here gets until a window shows it: an
/// agent's interface laid out for a terminal, not for a strip.
pub const COLS: u16 = 120;
pub const ROWS: u16 = 40;

/// How long after a paste Enter is pressed. Claude Code takes an Enter in the
/// same read as the end of a paste for part of it now and then; half a
/// second is what NeuroSima settled on against Orca.
pub const DELAY: Duration = Duration::from_millis(500);

/// How long a session without an agent's word must print nothing to count
/// as idle.
pub const QUIET: Duration = Duration::from_millis(1000);

/// How long `last-message` waits for the answer to the last prompt to
/// reach the transcript once the agent is out of its turn (D313): it was
/// seen a second behind the agent's word, at 330 ms to the host.
pub const ANSWER_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq)]
pub struct Ctl {
    pub command: Command,
    pub json: bool,
    /// For `Dirs::resolve`.
    pub dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Help,
    Sessions,
    Enqueue {
        id: String,
        text: Text,
    },
    Screen {
        id: String,
        lines: Option<u16>,
    },
    Send {
        id: String,
        text: Option<Text>,
        enter: bool,
        typed: bool,
        delay: Duration,
    },
    New(NewSession),
    Wait {
        id: String,
        until: Until,
        timeout: Option<Duration>,
        quiet: Duration,
    },
    LastMessage {
        id: String,
        transcript: Option<PathBuf>,
        wait: Duration,
    },
    Kill {
        id: String,
    },
    WorktreeNew {
        repo: PathBuf,
        branch: String,
        base: Option<String>,
        session: NewSession,
    },
    Transcribe {
        file: Option<PathBuf>,
        prepare: bool,
    },
    /// The host's integrations (D400).
    Integrations,
    /// The token read from `token_file` — `-` is standard input — so it is
    /// never a word of the command line, which `ps` and a history show.
    IntegrationConnect {
        id: String,
        token_file: String,
        base_url: Option<String>,
    },
    IntegrationDisconnect {
        id: String,
    },
    /// `file` — `-` is standard input — published on the host's paste
    /// service.
    IntegrationPublish {
        file: String,
        name: Option<String>,
        kind: Option<molf_proto::PasteKind>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Text {
    Literal(String),
    /// `--text -`: standard input, to its end.
    Stdin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSession {
    pub cwd: PathBuf,
    pub name: Option<String>,
    pub command: Option<String>,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    /// Not in a turn: the agent at its prompt, done, or waiting for a
    /// person — or, with no agent to say so, a terminal that went quiet.
    Idle,
    Working,
}

/// Why the command line was refused; each is a whole sentence of the
/// catalogue (`mod.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Usage {
    UnknownCommand(String),
    UnknownOption(String),
    MissingValue(String),
    MissingId,
    Missing(&'static str),
    BadNumber { option: String, value: String },
    BadUntil(String),
    Extra(String),
    MissingIntegration,
    BadKind(String),
}

#[derive(Default)]
struct Parsed {
    positional: Vec<String>,
    values: Vec<(String, String)>,
    switches: Vec<String>,
    dirs: Vec<String>,
}

impl Parsed {
    fn value(&self, flag: &str) -> Option<&str> {
        self.values.iter().rev().find(|(name, _)| name == flag).map(|(_, value)| value.as_str())
    }

    fn switch(&self, flag: &str) -> bool {
        self.switches.iter().any(|name| name == flag)
    }

    /// Only the flags in `allowed` may have been given: one that belongs to
    /// another command is as much a typo as one that belongs to none.
    fn only(&self, allowed: &[&str]) -> Result<(), Usage> {
        let given = self.values.iter().map(|(name, _)| name).chain(self.switches.iter());
        for name in given {
            if name != "--json" && !allowed.contains(&name.as_str()) {
                return Err(Usage::UnknownOption(name.clone()));
            }
        }
        Ok(())
    }

    fn number<T: std::str::FromStr>(&self, flag: &str) -> Result<Option<T>, Usage> {
        self.value(flag)
            .map(|value| {
                value.parse().map_err(|_| Usage::BadNumber { option: flag.to_string(), value: value.to_string() })
            })
            .transpose()
    }

    /// Seconds, fractions allowed: `--timeout 0.7`.
    fn seconds(&self, flag: &str) -> Result<Option<Duration>, Usage> {
        let Some(value) = self.value(flag) else { return Ok(None) };
        let bad = || Usage::BadNumber { option: flag.to_string(), value: value.to_string() };
        let secs: f64 = value.parse().map_err(|_| bad())?;
        Duration::try_from_secs_f64(secs).map(Some).map_err(|_| bad())
    }

    fn required(&self, flag: &'static str) -> Result<String, Usage> {
        self.value(flag).map(str::to_string).ok_or(Usage::Missing(flag))
    }
}

fn split(args: Vec<String>) -> Result<Parsed, Usage> {
    let mut parsed = Parsed::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        // `--flag=value`, and the flag alone with its value next.
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag.to_string(), Some(value.to_string())),
            _ => (arg.clone(), None),
        };
        let valued = VALUED.contains(&flag.as_str());
        let dir = DIR_FLAGS.contains(&flag.as_str());
        if valued || dir {
            let value = match inline {
                Some(value) => value,
                None => args.next().ok_or_else(|| Usage::MissingValue(flag.clone()))?,
            };
            if dir {
                parsed.dirs.extend([flag, value]);
            } else {
                parsed.values.push((flag, value));
            }
        } else if SWITCHES.contains(&flag.as_str()) && inline.is_none() {
            parsed.switches.push(flag);
        } else if arg == "-" || !arg.starts_with('-') {
            parsed.positional.push(arg);
        } else {
            return Err(Usage::UnknownOption(arg));
        }
    }
    Ok(parsed)
}

/// `args` are what follows `ctl`.
pub fn parse(args: Vec<String>) -> Result<Ctl, Usage> {
    let parsed = split(args)?;
    let json = parsed.switch("--json");
    let dirs = parsed.dirs.clone();
    let mut words = parsed.positional.iter().map(String::as_str);
    let command = match words.next() {
        None | Some("help") => Command::Help,
        _ if parsed.switch("--help") => Command::Help,
        Some("sessions" | "ls") => {
            parsed.only(&[])?;
            Command::Sessions
        }
        Some("screen") => {
            parsed.only(&["--lines"])?;
            Command::Screen { id: id(words.next())?, lines: parsed.number("--lines")? }
        }
        Some("send") if parsed.switch("--queue") => {
            parsed.only(&["--text", "--queue"])?;
            let text = match parsed.required("--text")?.as_str() {
                "-" => Text::Stdin,
                text => Text::Literal(text.to_owned()),
            };
            Command::Enqueue { id: id(words.next())?, text }
        }
        Some("send") => {
            parsed.only(&["--text", "--no-enter", "--type", "--delay-ms"])?;
            let text = parsed.value("--text").map(|text| match text {
                "-" => Text::Stdin,
                text => Text::Literal(text.to_string()),
            });
            let delay = parsed.number::<u64>("--delay-ms")?.map_or(DELAY, Duration::from_millis);
            let (enter, typed) = (!parsed.switch("--no-enter"), parsed.switch("--type"));
            Command::Send { id: id(words.next())?, text, enter, typed, delay }
        }
        Some("new") => {
            parsed.only(&["--cwd", "--name", "--command", "--cols", "--rows"])?;
            Command::New(new_session(&parsed, PathBuf::from(parsed.required("--cwd")?))?)
        }
        Some("wait") => {
            parsed.only(&["--until", "--timeout", "--quiet-ms"])?;
            let until = match parsed.value("--until").unwrap_or("idle") {
                "idle" => Until::Idle,
                "working" => Until::Working,
                other => return Err(Usage::BadUntil(other.to_string())),
            };
            let quiet = parsed.number::<u64>("--quiet-ms")?.map_or(QUIET, Duration::from_millis);
            Command::Wait { id: id(words.next())?, until, timeout: parsed.seconds("--timeout")?, quiet }
        }
        Some("last-message") => {
            parsed.only(&["--transcript", "--wait"])?;
            Command::LastMessage {
                id: id(words.next())?,
                transcript: parsed.value("--transcript").map(PathBuf::from),
                wait: parsed.seconds("--wait")?.unwrap_or(ANSWER_WAIT),
            }
        }
        Some("kill") => {
            parsed.only(&[])?;
            Command::Kill { id: id(words.next())? }
        }
        // A recording into text by the daemon's speech service (D388): a
        // file, `-` for standard input; `--prepare` loads the model first,
        // and alone only that.
        Some("transcribe") => {
            parsed.only(&["--prepare"])?;
            let prepare = parsed.switch("--prepare");
            let file = words.next().map(PathBuf::from);
            if file.is_none() && !prepare {
                return Err(Usage::Missing("FILE"));
            }
            Command::Transcribe { file, prepare }
        }
        Some("worktree") => match words.next() {
            Some("new") => {
                parsed.only(&["--repo", "--branch", "--base", "--name", "--command", "--cols", "--rows"])?;
                let repo = PathBuf::from(parsed.required("--repo")?);
                // The folder is decided by the branch once the repository is
                // known; until then it is the repository's.
                Command::WorktreeNew {
                    session: new_session(&parsed, repo.clone())?,
                    repo,
                    branch: parsed.required("--branch")?,
                    base: parsed.value("--base").map(str::to_string),
                }
            }
            Some(other) => return Err(Usage::UnknownCommand(format!("worktree {other}"))),
            None => return Err(Usage::UnknownCommand("worktree".into())),
        },
        Some("integrations") => match words.next() {
            None | Some("list") => {
                parsed.only(&[])?;
                Command::Integrations
            }
            Some("connect") => {
                parsed.only(&["--token-file", "--base-url"])?;
                Command::IntegrationConnect {
                    id: words.next().map(str::to_string).ok_or(Usage::MissingIntegration)?,
                    token_file: parsed.required("--token-file")?,
                    base_url: parsed.value("--base-url").map(str::to_string),
                }
            }
            Some("disconnect") => {
                parsed.only(&[])?;
                Command::IntegrationDisconnect {
                    id: words.next().map(str::to_string).ok_or(Usage::MissingIntegration)?,
                }
            }
            Some("publish") => {
                parsed.only(&["--name", "--kind"])?;
                let kind = parsed
                    .value("--kind")
                    .map(|kind| molf_proto::PasteKind::from_name(kind).ok_or_else(|| Usage::BadKind(kind.into())))
                    .transpose()?;
                Command::IntegrationPublish {
                    file: words.next().unwrap_or("-").to_string(),
                    name: parsed.value("--name").map(str::to_string),
                    kind,
                }
            }
            Some(other) => return Err(Usage::UnknownCommand(format!("integrations {other}"))),
        },
        Some(other) => return Err(Usage::UnknownCommand(other.to_string())),
    };
    if let Some(extra) = words.next() {
        return Err(Usage::Extra(extra.to_string()));
    }
    Ok(Ctl { command, json, dirs })
}

fn id(word: Option<&str>) -> Result<String, Usage> {
    word.map(str::to_string).ok_or(Usage::MissingId)
}

fn new_session(parsed: &Parsed, cwd: PathBuf) -> Result<NewSession, Usage> {
    Ok(NewSession {
        cwd,
        name: parsed.value("--name").map(str::to_string),
        command: parsed.value("--command").map(str::to_string),
        cols: parsed.number("--cols")?.unwrap_or(COLS),
        rows: parsed.number("--rows")?.unwrap_or(ROWS),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &str) -> Result<Ctl, Usage> {
        parse(line.split_whitespace().map(str::to_string).collect())
    }

    fn command(line: &str) -> Command {
        parse_line(line).expect(line).command
    }

    #[test]
    fn each_command_reads_its_own_flags() {
        assert_eq!(command("sessions --json"), Command::Sessions);
        assert_eq!(command("screen 3fa --lines 200"), Command::Screen { id: "3fa".into(), lines: Some(200) });
        assert_eq!(
            command("send 3fa --text - --no-enter"),
            Command::Send { id: "3fa".into(), text: Some(Text::Stdin), enter: false, typed: false, delay: DELAY }
        );
        assert_eq!(
            command("send 3fa --delay-ms=50"),
            Command::Send { id: "3fa".into(), text: None, enter: true, typed: false, delay: Duration::from_millis(50) }
        );
        assert_eq!(
            command("send 3fa --text 1 --type --no-enter"),
            Command::Send {
                id: "3fa".into(),
                text: Some(Text::Literal("1".into())),
                enter: false,
                typed: true,
                delay: DELAY
            }
        );
        assert_eq!(
            command("wait 3fa --until working --timeout 0.7"),
            Command::Wait {
                id: "3fa".into(),
                until: Until::Working,
                timeout: Some(Duration::from_millis(700)),
                quiet: QUIET
            }
        );
        assert_eq!(
            command("wait 3fa"),
            Command::Wait { id: "3fa".into(), until: Until::Idle, timeout: None, quiet: QUIET }
        );
        assert_eq!(
            command("last-message 3fa"),
            Command::LastMessage { id: "3fa".into(), transcript: None, wait: ANSWER_WAIT }
        );
        assert_eq!(
            command("last-message 3fa --wait 0 --transcript /t.jsonl"),
            Command::LastMessage { id: "3fa".into(), transcript: Some("/t.jsonl".into()), wait: Duration::ZERO }
        );
        assert_eq!(command("kill 3fa"), Command::Kill { id: "3fa".into() });
        assert_eq!(
            command("transcribe note.ogg --json"),
            Command::Transcribe { file: Some("note.ogg".into()), prepare: false }
        );
        assert_eq!(command("transcribe -"), Command::Transcribe { file: Some("-".into()), prepare: false });
        assert_eq!(command("transcribe --prepare"), Command::Transcribe { file: None, prepare: true });
        assert_eq!(command(""), Command::Help);
        assert_eq!(command("screen --help"), Command::Help);
    }

    #[test]
    fn new_and_worktree_take_a_session_s_shape() {
        let new = |cwd: &str, command: Option<&str>| NewSession {
            cwd: cwd.into(),
            name: Some("t".into()),
            command: command.map(str::to_string),
            cols: COLS,
            rows: ROWS,
        };
        assert_eq!(command("new --cwd /w --name t"), Command::New(new("/w", None)));
        assert_eq!(
            command("worktree new --repo /r --branch feat/x --name t --command claude"),
            Command::WorktreeNew {
                repo: "/r".into(),
                branch: "feat/x".into(),
                base: None,
                session: new("/r", Some("claude"))
            }
        );
    }

    /// A value with spaces arrives as one word from a shell or `execFile`.
    #[test]
    fn a_value_is_one_argument_whatever_it_holds() {
        let args = ["new", "--cwd", "/w", "--command", "claude --dangerously-skip-permissions", "--json"];
        let ctl = parse(args.iter().map(|a| a.to_string()).collect()).unwrap();
        let Command::New(session) = ctl.command else { panic!() };
        assert_eq!(session.command.as_deref(), Some("claude --dangerously-skip-permissions"));
        assert!(ctl.json);
    }

    #[test]
    fn directories_go_to_dirs_wherever_they_stand() {
        let ctl = parse_line("--runtime-dir /r sessions --state-dir=/s").unwrap();
        assert_eq!(ctl.dirs, ["--runtime-dir", "/r", "--state-dir", "/s"]);
        assert_eq!(ctl.command, Command::Sessions);
    }

    #[test]
    fn integrations_take_the_token_from_a_file_never_from_a_word() {
        assert_eq!(command("integrations"), Command::Integrations);
        assert_eq!(command("integrations list --json"), Command::Integrations);
        assert_eq!(
            command("integrations connect pastedev --token-file - --base-url http://127.0.0.1:9"),
            Command::IntegrationConnect {
                id: "pastedev".into(),
                token_file: "-".into(),
                base_url: Some("http://127.0.0.1:9".into())
            }
        );
        assert_eq!(
            command("integrations disconnect pastedev"),
            Command::IntegrationDisconnect { id: "pastedev".into() }
        );
        assert_eq!(
            command("integrations publish report.md --name r"),
            Command::IntegrationPublish { file: "report.md".into(), name: Some("r".into()), kind: None }
        );
        assert_eq!(
            command("integrations publish --kind html"),
            Command::IntegrationPublish { file: "-".into(), name: None, kind: Some(molf_proto::PasteKind::Html) }
        );
        assert_eq!(parse_line("integrations connect pastedev"), Err(Usage::Missing("--token-file")));
        assert_eq!(parse_line("integrations connect --token-file -"), Err(Usage::MissingIntegration));
        assert_eq!(
            parse_line("integrations connect pastedev --token pds_x"),
            Err(Usage::UnknownOption("--token".into()))
        );
        assert_eq!(parse_line("integrations publish --kind text"), Err(Usage::BadKind("text".into())));
        assert_eq!(parse_line("integrations forget"), Err(Usage::UnknownCommand("integrations forget".into())));
    }

    #[test]
    fn mistakes_are_refused_not_guessed() {
        assert_eq!(parse_line("sesions"), Err(Usage::UnknownCommand("sesions".into())));
        assert_eq!(parse_line("screen"), Err(Usage::MissingId));
        assert_eq!(parse_line("screen 3fa --text x"), Err(Usage::UnknownOption("--text".into())));
        assert_eq!(parse_line("screen 3fa --frobnicate"), Err(Usage::UnknownOption("--frobnicate".into())));
        assert_eq!(parse_line("screen 3fa --lines"), Err(Usage::MissingValue("--lines".into())));
        assert_eq!(
            parse_line("screen 3fa --lines many"),
            Err(Usage::BadNumber { option: "--lines".into(), value: "many".into() })
        );
        assert_eq!(parse_line("wait 3fa --until done"), Err(Usage::BadUntil("done".into())));
        assert_eq!(
            parse_line("wait 3fa --timeout -1"),
            Err(Usage::BadNumber { option: "--timeout".into(), value: "-1".into() })
        );
        assert_eq!(parse_line("new --name t"), Err(Usage::Missing("--cwd")));
        assert_eq!(parse_line("worktree new --repo /r"), Err(Usage::Missing("--branch")));
        assert_eq!(parse_line("worktree list"), Err(Usage::UnknownCommand("worktree list".into())));
        assert_eq!(parse_line("kill 3fa 4fb"), Err(Usage::Extra("4fb".into())));
        assert_eq!(parse_line("transcribe"), Err(Usage::Missing("FILE")));
        assert_eq!(parse_line("transcribe a.wav b.wav"), Err(Usage::Extra("b.wav".into())));
        assert_eq!(parse_line("send 3fa --prepare"), Err(Usage::UnknownOption("--prepare".into())));
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;
    fn parse_words(words: &[&str]) -> Result<Ctl, Usage> {
        parse(words.iter().map(|s| s.to_string()).collect())
    }
    #[test]
    fn queue_accepts_text_and_stdin_but_no_immediate_input_flags() {
        assert!(matches!(
            parse_words(&["send", "abc", "--queue", "--text", "-"]).unwrap().command,
            Command::Enqueue { text: Text::Stdin, .. }
        ));
        for flag in ["--no-enter", "--type"] {
            assert_eq!(
                parse_words(&["send", "abc", "--queue", "--text", "next", flag]),
                Err(Usage::UnknownOption(flag.into()))
            );
        }
        assert_eq!(parse_words(&["send", "abc", "--queue"]), Err(Usage::Missing("--text")));
    }
}
