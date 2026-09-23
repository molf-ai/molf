//! molf: one executable, two roles (A1).
//!
//!   molf [DIR]      the window: connect to the daemon (start one if none
//!                   answers), restore the windows, and with DIR open one more
//!                   with a terminal in that folder
//!   molf --daemon   the service that owns the sessions
//!
//! Every role takes `--config-dir`, `--state-dir` and `--runtime-dir`, so a
//! test never touches the person's own files. The window also takes `--json`:
//! it speaks JSON to the daemon instead of MessagePack (PR1), so a captured
//! conversation can be read by eye.

mod errors;
mod fonts;
mod gui;
mod i18n;
mod logging;
mod themes;

use molf_platform::Dirs;

/// The flags that take a directory; `Dirs` reads them.
const DIR_FLAGS: &[&str] = &["--config-dir", "--state-dir", "--runtime-dir"];

/// The command line, read once: a flag is a flag only where a flag can stand,
/// never as the value of another one.
#[derive(Debug, Default, PartialEq)]
struct Cli {
    daemon: bool,
    json: bool,
    /// The directory flags, each as `--flag VALUE`, for [`Dirs::resolve`].
    dir_flags: Vec<String>,
    folder: Option<String>,
}

#[derive(Debug, PartialEq)]
enum CliError {
    UnknownOption(String),
    MissingValue(String),
    ExtraArgument(String),
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Cli, CliError> {
    let mut cli = Cli::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            for rest in args.by_ref() {
                positional(&mut cli, rest)?;
            }
        } else if arg == "--daemon" {
            cli.daemon = true;
        } else if arg == "--json" {
            cli.json = true;
        } else if let Some(flag) = DIR_FLAGS.iter().find(|flag| arg == **flag) {
            let value = args.next().ok_or_else(|| CliError::MissingValue(arg.clone()))?;
            cli.dir_flags.extend([flag.to_string(), value]);
        } else if let Some((flag, value)) = arg.split_once('=').filter(|(flag, _)| DIR_FLAGS.contains(flag)) {
            cli.dir_flags.extend([flag.to_string(), value.to_string()]);
        } else if arg.starts_with('-') {
            return Err(CliError::UnknownOption(arg));
        } else {
            positional(&mut cli, arg)?;
        }
    }
    Ok(cli)
}

fn positional(cli: &mut Cli, arg: String) -> Result<(), CliError> {
    match cli.folder {
        None => {
            cli.folder = Some(arg);
            Ok(())
        }
        Some(_) => Err(CliError::ExtraArgument(arg)),
    }
}

fn main() {
    let cli = match parse(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(error) => {
            i18n::follow_system_language();
            let text = match error {
                CliError::UnknownOption(option) => t!("cli-unknown-option", option = option),
                CliError::MissingValue(option) => t!("cli-missing-value", option = option),
                CliError::ExtraArgument(argument) => t!("cli-extra-argument", argument = argument),
            };
            eprintln!("{text}");
            std::process::exit(2);
        }
    };
    logging::init(if cli.daemon { logging::Role::Daemon } else { logging::Role::Window });
    let dirs = Dirs::resolve(&cli.dir_flags);

    if cli.daemon {
        if let Err(error) = molf_daemon::run(dirs) {
            tracing::error!("daemon did not start: {error}");
            std::process::exit(1);
        }
        return;
    }

    i18n::follow_system_language();
    // A path that does not resolve is an error here and now — never a window
    // in the home folder under another name (A1). Relative to where molf was
    // started.
    let cwd = match cli.folder {
        None => None,
        Some(typed) => match std::fs::canonicalize(&typed).ok().filter(|dir| dir.is_dir()) {
            Some(dir) => Some(dir),
            None => {
                eprintln!("{}", t!("cli-no-such-folder", path = typed));
                std::process::exit(2);
            }
        },
    };
    std::process::exit(gui::run(dirs, cwd, cli.json));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_flag_is_a_flag_only_where_a_flag_stands() {
        let cli = parse(args("--state-dir --json --config-dir=/c src")).unwrap();
        assert!(!cli.json, "--json was the value of --state-dir");
        assert_eq!(cli.dir_flags, args("--state-dir --json --config-dir /c"));
        assert_eq!(cli.folder.as_deref(), Some("src"));
        assert!(parse(args("--runtime-dir --daemon")).is_ok_and(|cli| !cli.daemon));
    }

    #[test]
    fn a_folder_that_looks_like_a_flag_follows_the_double_dash() {
        assert_eq!(parse(args("-- --daemon")).unwrap().folder.as_deref(), Some("--daemon"));
        assert_eq!(parse(args("--daemon --")).unwrap(), Cli { daemon: true, ..Cli::default() });
    }

    #[test]
    fn what_the_line_cannot_mean_is_refused() {
        assert_eq!(parse(args("--verbose")), Err(CliError::UnknownOption("--verbose".into())));
        assert_eq!(parse(args("a b")), Err(CliError::ExtraArgument("b".into())));
        assert_eq!(parse(args("--state-dir")), Err(CliError::MissingValue("--state-dir".into())));
    }
}
