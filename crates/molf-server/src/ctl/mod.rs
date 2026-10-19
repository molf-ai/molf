//! `molf-server ctl`: the daemon for scripts — list the sessions, read a
//! screen, type into a session, start one, wait for its agent, read what the
//! agent last said, turn a recording into text. Each command is one watcher
//! connection to the daemon of this machine (`conn.rs`), made the way
//! `status` makes its own.
//!
//! A command of `molf-server` rather than a program of its own: the file
//! that runs the daemon is the file that goes to a server (RM1), and a
//! client of its build speaks its protocol by construction (D286).
//!
//! With `--json` every command prints one JSON object on standard output —
//! on failure too, `{"error": {"code", "message"}}`, the code stable and the
//! message the catalogue's. Without it, what a person or a shell pipe
//! wants: ids, text, nothing at all. The exit code is 0 for success; 1 for
//! "not yet" — a wait that timed out, a transcript with no answer in it; 2
//! for a mistake on the command line or no daemon to ask; 3 for a session
//! that is not there or has ended.
//!
//! Everything here reads what the daemon already tells every client — the
//! git checkout of a session too (`SessionInfo::repo`, S12). Two things it
//! does not tell are read beside it: on Linux, when the session's process
//! started and its terminal last printed
//! (`molf_platform::running::session_processes`), and the agent's
//! transcript (`claude.rs`).

mod args;
mod claude;
pub(crate) mod conn;
pub(crate) mod integrations;
mod screen;
mod submit;
mod wait;

use std::{
    io::Read as _,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use molf_platform::{Dirs, running::SessionProcess};
use molf_proto::{AgentInfo, Call, CallResult, Lifecycle, NewWorktree, SessionInfo, Spawn, WirePath, WorktreeFailure};
use serde_json::{Value, json};

use crate::t;
use args::{Command, NewSession, Text, Usage};
use conn::Conn;

/// What a command answers.
pub struct Answer {
    json: Value,
    /// Printed without `--json`; nothing when empty.
    text: String,
    exit: i32,
}

impl Answer {
    fn ok(json: Value, text: String) -> Self {
        Self { json, text, exit: 0 }
    }
}

/// Why a command did not do what it was asked: a stable code for scripts,
/// a sentence of the catalogue for people.
#[derive(Debug)]
pub struct Failure {
    code: &'static str,
    exit: i32,
    message: String,
}

impl Failure {
    pub fn new(code: &'static str, exit: i32, message: String) -> Self {
        Self { code, exit, message }
    }

    /// The sentence a person reads.
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// `args` are what follows `ctl`.
pub fn run(args: Vec<String>) -> i32 {
    let ctl = match args::parse(args) {
        Ok(ctl) => ctl,
        Err(usage) => {
            eprintln!("{}", usage_text(&usage));
            return 2;
        }
    };
    let dirs = Dirs::resolve(&ctl.dirs);
    let answered = match ctl.command {
        Command::Help => {
            println!("{}", t!("ctl-usage"));
            return 0;
        }
        Command::Sessions => sessions(&dirs),
        Command::Screen { id, lines } => screen(&dirs, &id, lines),
        Command::Send { id, text, enter, typed, delay } => send(&dirs, &id, text, typed, enter, delay),
        Command::Enqueue { id, text } => enqueue(&dirs, &id, text),
        Command::New(spec) => new(&dirs, &spec, None),
        Command::Wait { id, until, timeout, quiet } => wait::wait(&dirs, &id, until, timeout, quiet),
        Command::LastMessage { id, transcript, wait } => last_message(&dirs, &id, transcript, wait),
        Command::Kill { id } => kill(&dirs, &id),
        Command::WorktreeNew { repo, branch, base, session } => worktree_new(&dirs, &repo, &branch, base, session),
        Command::Integrations => integrations::list(&dirs),
        Command::IntegrationConnect { id, token_file, base_url } => {
            integrations::connect(&dirs, &id, &token_file, base_url)
        }
        Command::IntegrationDisconnect { id } => integrations::disconnect(&dirs, &id),
        Command::IntegrationPublish { file, name, kind } => integrations::publish(&dirs, &file, name, kind),
        Command::Transcribe { file, prepare } => transcribe(&dirs, file.as_deref(), prepare),
    };
    match answered {
        Ok(answer) => {
            if ctl.json {
                println!("{}", answer.json);
            } else if !answer.text.is_empty() {
                println!("{}", answer.text);
            }
            answer.exit
        }
        Err(failure) => {
            if ctl.json {
                println!("{}", json!({ "error": { "code": failure.code, "message": failure.message } }));
            } else {
                eprintln!("{}", failure.message);
            }
            failure.exit
        }
    }
}

fn usage_text(usage: &Usage) -> String {
    match usage {
        Usage::UnknownCommand(command) => t!("ctl-unknown-command", command = command.clone()),
        Usage::UnknownOption(option) => t!("server-unknown-option", option = option.clone()),
        Usage::MissingValue(option) => t!("server-missing-value", option = option.clone()),
        Usage::MissingId => t!("ctl-missing-id"),
        Usage::Missing(option) => t!("ctl-missing-option", option = option.to_string()),
        Usage::BadNumber { option, value } => t!("ctl-bad-number", option = option.clone(), value = value.clone()),
        Usage::BadUntil(value) => t!("ctl-bad-until", value = value.clone()),
        Usage::Extra(argument) => t!("ctl-extra-argument", argument = argument.clone()),
        Usage::MissingIntegration => t!("ctl-missing-integration"),
        Usage::BadKind(value) => t!("ctl-bad-kind", value = value.clone()),
    }
}

fn millis(at: SystemTime) -> Option<u64> {
    at.duration_since(SystemTime::UNIX_EPOCH).ok().map(|since| since.as_millis() as u64)
}

fn process_of<'a>(processes: &'a [SessionProcess], info: &SessionInfo) -> Option<&'a SessionProcess> {
    processes.iter().find(|process| process.session == info.id.0 && process.incarnation == info.incarnation)
}

fn agent_json(agent: &AgentInfo) -> Value {
    json!({
        "kind": agent.name,
        "state": serde_json::to_value(agent.state).unwrap_or_default(),
        "idle": agent.state != molf_proto::AgentState::Working,
        "waiting_for": agent.what,
        "seen": agent.seen,
    })
}

fn session_json(info: &SessionInfo, processes: &[SessionProcess]) -> Value {
    let process = process_of(processes, info);
    // `root` is the checkout the session is in, `repo` the repository's own
    // folder that every worktree of it shares (S12).
    let checkout = info
        .repo
        .as_ref()
        .map(|r| json!({ "root": r.worktree.display(), "branch": r.branch, "repo": r.root.display() }));
    json!({
        "id": info.id.to_string(),
        "incarnation": info.incarnation,
        "name": info.name,
        "user_name": info.user_name,
        "title": info.title,
        "cwd": info.cwd.display(),
        "git": checkout,
        "agent": info.agent.as_ref().map(agent_json),
        "queued": info.queued,
        "last_reply": info.last_reply,
        "running": info.lifecycle.is_running(),
        "failed": match &info.lifecycle {
            Lifecycle::Failed { reason } => Some(reason.clone()),
            Lifecycle::Running | Lifecycle::Ended => None,
        },
        "pinned": info.pinned,
        "cols": info.cols,
        "rows": info.rows,
        "started_at": process.and_then(|p| p.started).and_then(millis),
        "last_output_at": process.and_then(|p| p.printed).and_then(millis),
    })
}

fn sessions(dirs: &Dirs) -> Result<Answer, Failure> {
    let conn = Conn::open(dirs, false)?;
    let sessions = conn.sessions();
    conn.close();
    let sessions = sessions?;
    let processes = molf_platform::running::session_processes(dirs).unwrap_or_default();
    let listed: Vec<Value> = sessions.iter().map(|info| session_json(info, &processes)).collect();
    // A line per session for a shell: data separated by tabs, no words.
    let text = sessions
        .iter()
        .map(|info| {
            let state = info.agent.as_ref().map_or("-".to_string(), |agent| {
                serde_json::to_value(agent.state).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
            });
            format!("{}\t{}\t{}\t{}", info.id, state, info.name, info.cwd.display())
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Answer::ok(json!({ "sessions": listed }), text))
}

fn screen(dirs: &Dirs, id: &str, lines: Option<u16>) -> Result<Answer, Failure> {
    let conn = Conn::open(dirs, false)?;
    let read = conn.find(id).and_then(|info| {
        let overscan = lines.map_or(0, |lines| lines.saturating_sub(info.rows));
        conn.screen(&info, overscan).map(|replica| (info, replica))
    });
    conn.close();
    let (info, replica) = read?;
    let text = screen::read(&replica, lines.map(usize::from));
    let value = json!({
        "id": info.id.to_string(),
        "incarnation": info.incarnation,
        "title": info.title,
        "cols": replica.screen.cols,
        "rows": replica.screen.rows.len(),
        "lines": text.lines,
        "cursor": text.cursor.map(|(row, col)| json!({ "row": row, "col": col })),
        "scrolled_back": text.scrolled_back,
    });
    Ok(Answer::ok(value, text.lines.join("\n")))
}

/// What `--text` names: the text itself, or standard input with its last
/// line break taken off — what `echo` and a here-document add and nobody
/// meant to paste.
fn text_of(text: Option<Text>) -> Result<Vec<u8>, Failure> {
    match text {
        None => Ok(Vec::new()),
        Some(Text::Literal(text)) => Ok(text.into_bytes()),
        Some(Text::Stdin) => {
            let mut bytes = Vec::new();
            std::io::stdin()
                .read_to_end(&mut bytes)
                .map_err(|error| Failure::new("stdin", 2, t!("ctl-stdin-unreadable", error = error.to_string())))?;
            while bytes.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
                bytes.pop();
            }
            Ok(bytes)
        }
    }
}

fn enqueue(dirs: &Dirs, id: &str, text: Text) -> Result<Answer, Failure> {
    let text = String::from_utf8_lossy(&text_of(Some(text))?).into_owned();
    let conn = Conn::open(dirs, false)?;
    let result = conn.find(id).and_then(|info| {
        match conn.call(Call::Enqueue {
            session: info.id,
            incarnation: info.incarnation,
            text,
            attachments: Vec::new(),
        }) {
            CallResult::Enqueued { id } => {
                Ok(Answer::ok(json!({"id": info.id.to_string(), "queued": id}), id.to_string()))
            }
            other => Err(conn::unexpected(other)),
        }
    });
    conn.close();
    result
}

fn send(
    dirs: &Dirs,
    id: &str,
    text: Option<Text>,
    typed: bool,
    enter: bool,
    delay: Duration,
) -> Result<Answer, Failure> {
    let text = text_of(text)?;
    let conn = Conn::open(dirs, false)?;
    let sent = conn.find(id).and_then(|info| {
        if !info.lifecycle.is_running() {
            return Err(conn::gone(info.id));
        }
        submit::submit(&conn, &info, &text, typed, enter, delay).map(|()| info)
    });
    conn.close();
    let info = sent?;
    let sent = json!({ "id": info.id.to_string(), "pasted": text.len(), "typed": typed, "enter": enter });
    Ok(Answer::ok(sent, String::new()))
}

/// A new session in `spec.cwd`, with the shell of the daemon's settings,
/// and `spec.command` typed into it once its prompt is up: the session
/// outlives the command, as a terminal a person opened would.
fn new(dirs: &Dirs, spec: &NewSession, worktree: Option<Value>) -> Result<Answer, Failure> {
    let cwd = std::fs::canonicalize(&spec.cwd).ok().filter(|cwd| cwd.is_dir()).ok_or_else(|| {
        Failure::new("not_a_folder", 2, t!("ctl-not-a-folder", path = spec.cwd.display().to_string()))
    })?;
    let conn = Conn::open(dirs, true)?;
    let made = start(&conn, spec, cwd);
    conn.close();
    let info = made?;
    let mut value = json!({
        "id": info.id.to_string(),
        "incarnation": info.incarnation,
        "name": info.name,
        "cwd": info.cwd.display(),
        "command": spec.command,
    });
    if let Some(worktree) = worktree {
        value["worktree"] = worktree;
    }
    Ok(Answer::ok(value, info.id.to_string()))
}

fn start(conn: &Conn, spec: &NewSession, cwd: PathBuf) -> Result<SessionInfo, Failure> {
    let spawn = Spawn {
        cwd: WirePath::new(cwd),
        program: None,
        args: Vec::new(),
        cols: spec.cols,
        rows: spec.rows,
        name: spec.name.clone(),
    };
    let info = match conn.call(Call::Spawn(spawn)) {
        CallResult::Spawned { session } => session,
        other => return Err(conn::unexpected(other)),
    };
    if let Some(command) = &spec.command {
        conn.settle(&info, Duration::from_millis(300), Duration::from_secs(10))?;
        submit::submit(conn, &info, command.as_bytes(), false, true, Duration::from_millis(100))?;
    }
    Ok(info)
}

fn kill(dirs: &Dirs, id: &str) -> Result<Answer, Failure> {
    let conn = Conn::open(dirs, false)?;
    let killed = conn.find(id).and_then(|info| {
        conn.ok(Call::Kill { session: info.id, incarnation: info.incarnation, if_idle: false }).map(|()| info)
    });
    conn.close();
    let info = killed?;
    Ok(Answer::ok(json!({ "id": info.id.to_string(), "killed": true }), String::new()))
}

/// Where the session's transcript is. The daemon does not pass the path the
/// agent's `SessionStart` hook names yet; when it does, it is taken from
/// `info` here, and the search stays for agents started before it.
fn transcript_of(info: &SessionInfo, process: Option<&SessionProcess>) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let configured = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    let configs = claude::config_dirs(home.as_deref(), configured);
    // A transcript written before this incarnation started is another
    // session's; a few seconds of slack for clocks read apart.
    let since = process.and_then(|p| p.started).and_then(|at| at.checked_sub(Duration::from_secs(2)));
    claude::find(info.cwd.as_path(), &configs, since)
}

/// What the agent last said. Out of its turn that is the answer to the
/// last prompt, which reaches the transcript a moment after the agent says
/// it is idle: it is waited for, up to `wait` (D313). In a turn, what it
/// said so far is all there is, and nothing is waited for.
fn last_message(dirs: &Dirs, id: &str, transcript: Option<PathBuf>, wait: Duration) -> Result<Answer, Failure> {
    let conn = Conn::open(dirs, false)?;
    let found = conn.find(id);
    conn.close();
    let info = found?;
    let working = info.agent.as_ref().is_some_and(|agent| agent.state == molf_proto::AgentState::Working);
    let processes = match transcript {
        Some(_) => Vec::new(),
        None => molf_platform::running::session_processes(dirs).unwrap_or_default(),
    };
    let locate = || transcript.clone().or_else(|| transcript_of(&info, process_of(&processes, &info)));
    let (path, reading) =
        claude::read_answered(locate, if working { Duration::ZERO } else { wait }).map_err(|unread| match unread {
            claude::Unread::Missing => {
                Failure::new("no_transcript", 1, t!("ctl-no-transcript", id = info.id.to_string()))
            }
            claude::Unread::Failed(path, error) => Failure::new(
                "no_transcript",
                1,
                t!("ctl-transcript-unreadable", path = path.display().to_string(), error = error.to_string()),
            ),
        })?;
    let shown = path.display().to_string();
    let message = match (reading.last, reading.answered || working) {
        (Some(message), true) => message,
        (None, _) => return Err(Failure::new("no_message", 1, t!("ctl-no-message", path = shown))),
        // The answer before is not this prompt's: saying it would be a
        // wrong answer that looks right.
        (Some(_), false) => {
            return Err(Failure::new("no_answer", 1, t!("ctl-no-answer", id = info.id.to_string(), path = shown)));
        }
    };
    let value = json!({
        "id": info.id.to_string(),
        "transcript": shown,
        "conversation": message.conversation,
        "at": message.at,
        "text": message.text,
    });
    Ok(Answer::ok(value, message.text))
}

/// How long making a worktree may take: `git worktree add` checks out the
/// whole tree, which in a large repository is seconds, not the moment the
/// other calls take.
const WORKTREE_ANSWER: Duration = Duration::from_secs(120);

/// A worktree made by the daemon's `CreateWorktree` — the window's call,
/// so both make them alike (D315) — and a session in it.
fn worktree_new(
    dirs: &Dirs,
    repo: &Path,
    branch: &str,
    base: Option<String>,
    mut session: NewSession,
) -> Result<Answer, Failure> {
    // The daemon's folder is not this command's: a relative path is made
    // whole here.
    let repo = std::fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
    let request = NewWorktree {
        repo: WirePath::new(repo),
        branch: branch.to_string(),
        base,
        path: None,
        fetch: false,
        copy_env: false,
        setup: false,
    };
    let conn = Conn::open(dirs, true)?;
    let answered = conn.client.call_blocking(Call::CreateWorktree(request), WORKTREE_ANSWER);
    conn.close();
    let made = match answered {
        CallResult::WorktreeCreated(made) => made,
        CallResult::WorktreeRefused(refused) => return Err(worktree_failure(refused)),
        other => return Err(conn::unexpected(other)),
    };
    session.cwd = made.path.as_path().to_path_buf();
    let worktree = json!({
        "path": made.path.display(),
        "branch": made.branch,
        "repo": made.repo.display(),
        "new_branch": made.new_branch,
    });
    new(dirs, &session, Some(worktree))
}

/// How long a recording may take at the daemon: the first use of a
/// whisper model downloads it, and the daemon gives that fifteen minutes.
const TRANSCRIBE_ANSWER: Duration = Duration::from_secs(20 * 60);

/// A recording into text by the daemon's speech service (D388): the same
/// call and the same configuration as the window's dictation, the text on
/// standard output and nowhere else. `prepare` first loads the model and
/// says where it runs, which also tells the load from the recording.
fn transcribe(dirs: &Dirs, file: Option<&Path>, prepare: bool) -> Result<Answer, Failure> {
    let audio = file.map(read_audio).transpose()?;
    let conn = Conn::open(dirs, false)?;
    let answered = heard(&conn, audio, prepare);
    conn.close();
    answered
}

fn heard(conn: &Conn, audio: Option<Vec<u8>>, prepare: bool) -> Result<Answer, Failure> {
    let mut value = json!({});
    let mut said = String::new();
    if prepare {
        let started = std::time::Instant::now();
        match conn.client.call_blocking(Call::PrepareTranscribe, TRANSCRIBE_ANSWER) {
            CallResult::TranscribeReady { model, device, compute_type } => {
                said = [Some(model.clone()), device.clone(), compute_type.clone()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" ");
                value["ready"] = json!({
                    "model": model,
                    "device": device,
                    "compute_type": compute_type,
                    "seconds": started.elapsed().as_secs_f64(),
                });
            }
            other => return Err(voice_failure(other)),
        }
    }
    if let Some(audio) = audio {
        let (bytes, started) = (audio.len(), std::time::Instant::now());
        match conn.client.call_blocking(Call::Transcribe { audio }, TRANSCRIBE_ANSWER) {
            CallResult::Text { text } => {
                value["text"] = json!(text);
                value["bytes"] = json!(bytes);
                value["seconds"] = json!(started.elapsed().as_secs_f64());
                said = text;
            }
            other => return Err(voice_failure(other)),
        }
    }
    Ok(Answer::ok(value, said))
}

/// The recording's bytes: a file, or standard input for `-`.
fn read_audio(path: &Path) -> Result<Vec<u8>, Failure> {
    if path == Path::new("-") {
        let mut bytes = Vec::new();
        std::io::stdin()
            .read_to_end(&mut bytes)
            .map_err(|error| Failure::new("stdin", 2, t!("ctl-stdin-unreadable", error = error.to_string())))?;
        return Ok(bytes);
    }
    std::fs::read(path).map_err(|error| {
        Failure::new(
            "unreadable",
            2,
            t!("ctl-file-unreadable", path = path.display().to_string(), error = error.to_string()),
        )
    })
}

/// Why there is no text, in the words of this catalogue: the daemon's
/// reason is typed (V6), and the details in it are a service's or a
/// Python's, quoted.
fn voice_failure(result: CallResult) -> Failure {
    use molf_proto::VoiceFailure;
    let CallResult::Error(error) = &result else { return conn::unexpected(result) };
    let message = match error.voice_failure() {
        None => return conn::refused(error),
        Some(VoiceFailure::Disabled) => t!("ctl-voice-disabled"),
        Some(VoiceFailure::NoApiKey) => t!("ctl-voice-no-api-key"),
        Some(VoiceFailure::TooLong) => t!("ctl-voice-too-long"),
        Some(VoiceFailure::Transport { message }) => t!("ctl-voice-unreachable", error = message.clone()),
        Some(VoiceFailure::Refused { status, message }) => {
            t!("ctl-voice-refused", status = status.to_string(), error = message.clone())
        }
        Some(VoiceFailure::NoPython { command, message }) => {
            t!("ctl-voice-no-python", command = command.clone(), error = message.clone())
        }
        Some(VoiceFailure::NoWhisper { command, message }) => {
            t!("ctl-voice-no-whisper", command = command.clone(), error = message.clone())
        }
        Some(VoiceFailure::NoModel { model, message }) => {
            t!("ctl-voice-no-model", model = model.clone(), error = message.clone())
        }
        Some(VoiceFailure::Recogniser { message }) => t!("ctl-voice-recogniser", error = message.clone()),
    };
    Failure::new("voice", 2, message)
}

/// Why the daemon made no worktree, with the codes `worktree new` had
/// before it asked the daemon.
fn worktree_failure(refused: WorktreeFailure) -> Failure {
    match refused {
        WorktreeFailure::Exists { path } => {
            Failure::new("worktree_exists", 2, t!("ctl-worktree-exists", path = path.display()))
        }
        WorktreeFailure::Git { said } => Failure::new("git", 2, t!("ctl-git-failed", error = said)),
        WorktreeFailure::NotARepository { path } => {
            Failure::new("git", 2, t!("ctl-not-a-repository", path = path.display()))
        }
        WorktreeFailure::BadBranch { branch } => Failure::new("git", 2, t!("ctl-bad-branch", branch = branch)),
        // Neither is an answer to making one.
        other @ (WorktreeFailure::Main | WorktreeFailure::Dirty { .. }) => {
            Failure::new("git", 2, t!("ctl-git-failed", error = format!("{other:?}")))
        }
    }
}
