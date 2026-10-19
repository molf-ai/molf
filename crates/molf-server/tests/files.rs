//! A file a terminal names, read for a window through a daemon of the
//! test's own (D449): by the path the terminal shows, against the session's
//! folder, and only a text file of a sane size.

#![cfg(unix)]

mod common;

use common::*;
use molf_proto::*;

fn refused(peer: &Peer, call: Call) -> FileFailure {
    match peer.call(call) {
        CallResult::FileRefused(failure) => failure,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_window_afar_reads_a_markdown_file_by_the_path_its_terminal_shows() {
    let daemon = start();
    // The Mac's window, through `molf-server proxy` (D206).
    let window = connect_afar(&daemon);
    let temp = temp_dir("molf-files");
    let project = folder(temp.path(), "project");
    std::fs::create_dir_all(project.join("docs")).unwrap();
    std::fs::write(project.join("docs/readme.md"), "# Read me\n\nSee [usage](usage.md).\n").unwrap();
    let session = window.spawn_program(&project, Some(sh()), &[]).id;

    let read = |path: &str| Call::ReadFile { session, path: path.into() };
    let CallResult::File(file) = window.call(read("docs/readme.md")) else { panic!("the file") };
    assert_eq!(file.text, "# Read me\n\nSee [usage](usage.md).\n");
    assert_eq!(file.path.as_path(), project.join("docs/readme.md"), "where it is, absolute");
    let absolute = project.join("docs/readme.md").to_string_lossy().into_owned();
    assert!(matches!(window.call(read(&absolute)), CallResult::File(again) if again == file));

    assert_eq!(
        refused(&window, read("docs/usage.md")),
        FileFailure::NotFound { path: WirePath::new(project.join("docs/usage.md")) }
    );
    assert!(matches!(refused(&window, read("docs")), FileFailure::NotAFile { .. }));
    assert!(matches!(refused(&window, read("/dev/zero")), FileFailure::NotAFile { .. }), "a device is never read");
    std::fs::File::create(project.join("dump.md")).unwrap().set_len(READ_FILE_MAX + 1).unwrap();
    assert!(matches!(
        refused(&window, read("dump.md")),
        FileFailure::TooLarge { size, .. } if size == READ_FILE_MAX + 1
    ));

    let error = window.error(Call::ReadFile { session: SessionId(424242), path: "docs/readme.md".into() });
    assert_eq!(error.code, ErrorCode::NoSuchSession);
}
