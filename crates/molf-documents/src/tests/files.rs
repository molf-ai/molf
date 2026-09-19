//! A working file as a document: what is read, what is refused, what is said
//! about what cannot be shown (V3, V12, V13, TS6 "viewing").

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};

use molf_proto::{DocumentSource, DocumentStatus, ErrorCode, Observation, RefusedReason, WirePath};

use super::support::{Bench, assert_quiet, text_of};
use crate::DocKey;

#[test]
fn a_file_outside_any_repository_opens_as_loading_then_ready() {
    let bench = Bench::new();
    bench.write("notes/plan.txt", "first\nsecond\n");
    let key = bench.open_file(1, "notes/plan.txt");

    let states = {
        bench.wait_status(key, DocumentStatus::Ready);
        bench.seen.of(key)
    };
    assert_eq!(states[0].status, DocumentStatus::Loading);
    assert_eq!(states[0].revision, 0);
    assert!(states[0].body.is_none());

    let ready = &states[1];
    assert_eq!((ready.status, ready.revision, ready.size), (DocumentStatus::Ready, 1, 13));
    assert_eq!(ready.document, 1);
    assert_eq!(ready.observation, Observation::Native);
    assert_eq!(ready.language.as_deref(), Some("plain"));
    let text = text_of(ready).unwrap();
    assert_eq!((text.text.as_str(), text.encoding.as_str()), ("first\nsecond\n", "utf-8"));
    assert!(text.highlights.is_empty() && text.kinds.is_empty());

    bench.settle();
    assert!(!bench.docs.has_work());
}

#[test]
fn a_missing_file_is_missing_not_empty_and_appears_when_created() {
    let bench = Bench::new();
    let key = bench.open_file(1, "later.txt");
    let missing = bench.wait_status(key, DocumentStatus::Missing);
    assert!(missing.body.is_none());
    assert_eq!(missing.revision, 1);

    bench.write("later.txt", "");
    assert_eq!(bench.fake.fire_entry(&bench.root, "later.txt"), 1);
    // An empty file is a document with an empty text — a different thing.
    let ready = bench.wait_text(key, "");
    assert_eq!((ready.status, ready.revision), (DocumentStatus::Ready, 2));

    fs::remove_file(bench.root.join("later.txt")).unwrap();
    bench.fake.fire_entry(&bench.root, "later.txt");
    let gone = bench
        .seen
        .wait(key, "missing again", |s| (s.status == DocumentStatus::Missing && s.revision == 3).then(|| s.clone()));
    assert!(gone.body.is_none());
}

#[test]
fn encodings_are_recognised_and_nothing_undecodable_is_shown_as_text() {
    let bench = Bench::new();
    let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("añ𝄞\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
    bench.write("utf16.txt", &utf16);
    bench.write("bom.txt", b"\xEF\xBB\xBFhello\n");
    bench.write("latin1.txt", b"caf\xe9\n");
    bench.write("image.png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    bench.write("nul.rs", b"fn main() {}\0\n");

    let utf16_key = bench.open_file(1, "utf16.txt");
    let state = bench.wait_status(utf16_key, DocumentStatus::Ready);
    let text = text_of(&state).unwrap();
    assert_eq!((text.text.as_str(), text.encoding.as_str()), ("añ𝄞\n", "utf-16le"));
    assert_eq!(state.size, utf16.len() as u64, "the size is the file's, not the decoded text's");

    let bom = bench.wait_status(bench.open_file(2, "bom.txt"), DocumentStatus::Ready);
    let text = text_of(&bom).unwrap();
    assert_eq!((text.text.as_str(), text.encoding.as_str()), ("hello\n", "utf-8-bom"));

    // An extension proves nothing (V13): `.rs` with a NUL in it is binary.
    for (document, name, reason, size) in
        [(3, "latin1.txt", "invalid_utf8", 5), (4, "image.png", "binary", 16), (5, "nul.rs", "binary", 14)]
    {
        let state = bench.wait_status(bench.open_file(document, name), DocumentStatus::Unsupported);
        assert!(state.body.is_none(), "{name}");
        assert_eq!(state.size, size, "{name}: metadata is still reported");
        let error = state.error.expect("the reason travels with the state");
        assert_eq!(error.code, ErrorCode::Unsupported);
        assert_eq!(error.message.as_deref(), Some(reason), "{name}");
    }
}

#[test]
fn a_path_cannot_leave_its_root() {
    let bench = Bench::new();
    fs::write(bench.outside().join("secret.txt"), "secret").unwrap();
    bench.write("inside.txt", "inside");
    let key = DocKey { client: 1, document: 1 };

    // What needs no disk is refused before anything is opened or published.
    let absolute = bench.outside().join("secret.txt");
    for path in ["../secret.txt", "a/../../secret.txt", absolute.to_str().unwrap()] {
        let error = bench.docs.open(key, bench.file_source(path), None).unwrap_err();
        assert_eq!((error.code, error.reason()), (ErrorCode::Refused, Some(RefusedReason::OutsideRoot)), "{path}");
    }
    let relative_root = DocumentSource::File { root: WirePath::from("relative/root"), path: WirePath::from("x") };
    assert_eq!(bench.docs.open(key, relative_root, None).unwrap_err().code, ErrorCode::Failed);
    assert_eq!(bench.seen.count(), 0);

    // A link needs the disk, so it is the read that refuses — file or folder.
    symlink(bench.outside().join("secret.txt"), bench.root.join("link.txt")).unwrap();
    symlink(bench.outside(), bench.root.join("up")).unwrap();
    for (document, path) in [(2, "link.txt"), (3, "up/secret.txt"), (4, "up/not-there.txt")] {
        let state = bench.wait_status(bench.open_file(document, path), DocumentStatus::Error);
        assert!(state.body.is_none(), "{path}");
        assert_eq!(state.error.unwrap().reason(), Some(RefusedReason::OutsideRoot), "{path}");
    }
    for state in bench.seen.of(DocKey { client: 1, document: 2 }) {
        assert!(state.body.is_none(), "nothing from outside the root was ever sent");
    }

    // A link that stays inside is just a file.
    symlink("inside.txt", bench.root.join("alias.txt")).unwrap();
    bench.wait_text(bench.open_file(5, "alias.txt"), "inside");
}

#[test]
fn a_fifo_a_socket_and_a_folder_are_never_read() {
    let bench = Bench::new();
    let fifo = bench.root.join("pipe");
    let path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let _socket = std::os::unix::net::UnixListener::bind(bench.root.join("sock")).unwrap();
    fs::create_dir(bench.root.join("folder")).unwrap();

    // Opening a FIFO for reading waits for a writer. There is none: if the
    // service opened it, this test would hang rather than fail.
    for (document, name, reason) in
        [(1, "pipe", "special_file"), (2, "sock", "special_file"), (3, "folder", "directory")]
    {
        let state = bench.wait_status(bench.open_file(document, name), DocumentStatus::Unsupported);
        assert_eq!(state.error.unwrap().message.as_deref(), Some(reason), "{name}");
    }
    bench.settle();
}

#[test]
fn highlights_come_with_the_text_and_the_language_can_be_overridden() {
    let bench = Bench::new();
    bench.write("main.rs", "fn main() { let s = \"x\"; }\n");
    bench.write("Cargo.toml", "[package]\nname = \"molf\"\n");
    bench.write("data.xyz", "fn main() {}\n");

    let rust = bench.wait_status(bench.open_file(1, "main.rs"), DocumentStatus::Ready);
    assert_eq!(rust.language.as_deref(), Some("rust"));
    let body = text_of(&rust).unwrap();
    let kind_at = |text: &str| {
        let at = body.text.find(text).unwrap() as u32;
        let range =
            body.highlights.iter().find(|range| range.0 == at).unwrap_or_else(|| panic!("no range at {text:?}"));
        body.kinds[range.2 as usize].clone()
    };
    assert!(kind_at("fn").starts_with("keyword"));
    assert!(kind_at("\"x\"").starts_with("string"));
    // One update: the ranges arrived under the revision of the text.
    assert_eq!(bench.seen.of(DocKey { client: 1, document: 1 }).len(), 2, "Loading, then text with ranges");

    let toml = bench.wait_status(bench.open_file(2, "Cargo.toml"), DocumentStatus::Ready);
    assert_eq!(toml.language.as_deref(), Some("toml"));
    assert!(!text_of(&toml).unwrap().highlights.is_empty());

    // Unknown: plain text, and not an error.
    let key = bench.open_file(3, "data.xyz");
    let plain = bench.wait_status(key, DocumentStatus::Ready);
    assert_eq!(plain.language.as_deref(), Some("plain"));
    assert!(plain.error.is_none() && text_of(&plain).unwrap().highlights.is_empty());

    // The person says it is Rust. Same text, new ranges: a new revision.
    bench.docs.set_language(key, Some("rust".into()));
    let forced = bench
        .seen
        .wait(key, "rust ranges", |s| (s.language.as_deref() == Some("rust") && s.body.is_some()).then(|| s.clone()));
    assert_eq!(forced.revision, plain.revision + 1);
    assert!(!text_of(&forced).unwrap().highlights.is_empty());

    // A language nobody has heard of is plain, not a failure; `None` goes
    // back to the automatic choice, which here is plain as well.
    bench.docs.set_language(key, Some("klingon".into()));
    let unknown = bench.seen.wait(key, "plain again", |s| (s.revision == forced.revision + 1).then(|| s.clone()));
    assert_eq!((unknown.status, unknown.language.as_deref()), (DocumentStatus::Ready, Some("plain")));
    assert!(text_of(&unknown).unwrap().highlights.is_empty());

    assert!(bench.docs.languages().iter().any(|id| id == "rust"));
    assert!(bench.docs.languages().iter().any(|id| id == "plain"));
}

#[test]
fn a_language_given_at_open_wins_over_the_extension() {
    let bench = Bench::new();
    bench.write("config.txt", "[a]\nb = 1\n");
    let key = DocKey { client: 1, document: 1 };
    bench.docs.open(key, bench.file_source("config.txt"), Some("toml".into())).unwrap();
    let state = bench.wait_status(key, DocumentStatus::Ready);
    assert_eq!(state.language.as_deref(), Some("toml"));
    assert!(!text_of(&state).unwrap().highlights.is_empty());
}

#[test]
fn captured_names_what_the_current_revision_showed_and_nothing_older() {
    let bench = Bench::new();
    bench.write("a.txt", "abc");
    let key = bench.open_file(1, "a.txt");
    let ready = bench.wait_status(key, DocumentStatus::Ready);

    let captured = bench.docs.captured(key, ready.revision).unwrap();
    assert_eq!(captured.worktree_version, "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(
        (captured.root.as_path(), captured.path.to_str(), captured.side),
        (bench.root.as_path(), Some("a.txt"), None)
    );
    assert!(bench.docs.captured(key, ready.revision + 1).is_none());
    assert!(bench.docs.captured(DocKey { client: 9, document: 9 }, 1).is_none());

    bench.write("a.txt", "abcd");
    bench.fake.fire_entry(&bench.root, "a.txt");
    let next = bench.wait_text(key, "abcd");
    assert!(bench.docs.captured(key, ready.revision).is_none(), "the revision the person saw is gone: that is `stale`");
    assert_ne!(bench.docs.captured(key, next.revision).unwrap().worktree_version, captured.worktree_version);

    fs::remove_file(bench.root.join("a.txt")).unwrap();
    bench.fake.fire_entry(&bench.root, "a.txt");
    let missing = bench.wait_status(key, DocumentStatus::Missing);
    assert_eq!(bench.docs.captured(key, missing.revision).unwrap().worktree_version, "absent");
}

#[test]
fn a_read_that_arrives_late_never_replaces_a_newer_document() {
    let bench = Bench::new();
    bench.write("slow.txt", "SLOW");
    bench.write("fast.txt", "FAST");
    let key = DocKey { client: 1, document: 7 };

    // Holds the hand-over of `slow.txt` until the test lets go: the read has
    // happened, its answer has not been applied.
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let held = gate.clone();
    bench.docs.set_before_apply(Some(Arc::new(move |_, path| {
        if path.ends_with("slow.txt") {
            let (open, changed) = &*held;
            let _unused = changed.wait_while(open.lock().unwrap(), |open| !*open).unwrap();
        }
    })));

    bench.docs.open(key, bench.file_source("slow.txt"), None).unwrap();
    thread::sleep(Duration::from_millis(100));
    // The tab is pointed elsewhere under the same id while the first read is
    // still out. B is asked after A and answers before it.
    bench.docs.open(key, bench.file_source("fast.txt"), None).unwrap();
    let fast = bench.wait_text(key, "FAST");

    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    bench.settle();
    assert_quiet(&bench.seen, "the late answer about slow.txt was dropped");

    let states = bench.seen.of(key);
    assert!(states.iter().all(|state| text_of(state).is_none_or(|text| text.text != "SLOW")), "{states:#?}");
    assert_eq!(bench.last(key).revision, fast.revision);
    assert!(states.windows(2).all(|pair| pair[0].revision <= pair[1].revision), "revisions never go back");
}

#[test]
fn closing_a_document_ends_it_even_with_a_read_in_flight() {
    let bench = Bench::new();
    bench.write("a.txt", "one");
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let held = gate.clone();
    bench.docs.set_before_apply(Some(Arc::new(move |_, _| {
        let (open, changed) = &*held;
        let _unused = changed.wait_while(open.lock().unwrap(), |open| !*open).unwrap();
    })));

    let key = bench.open_file(1, "a.txt");
    thread::sleep(Duration::from_millis(100));
    assert!(bench.docs.has_work(), "a read is in flight");
    bench.docs.close(key);
    let published = bench.seen.count();

    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    bench.settle();
    assert_eq!(bench.seen.count(), published, "the read finished into nothing");
    assert_eq!(bench.fake.live(), 0, "and its subscriptions went with it");
    assert!(bench.docs.captured(key, 1).is_none());
}

#[test]
fn a_document_that_takes_for_ever_does_not_hold_up_its_neighbours() {
    let bench = Bench::new();
    bench.write("huge.log", "imagine a gigabyte");
    bench.write("small.txt", "small");
    // Stands in for a parse that does not end: the worker that has
    // `huge.log` stays busy until the test is over.
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let held = gate.clone();
    bench.docs.set_before_apply(Some(Arc::new(move |_, path| {
        if path.ends_with("huge.log") {
            let (open, changed) = &*held;
            let _unused = changed.wait_while(open.lock().unwrap(), |open| !*open).unwrap();
        }
    })));

    let huge = bench.open_file(1, "huge.log");
    thread::sleep(Duration::from_millis(50));
    let small = bench.open_file(2, "small.txt");
    bench.wait_text(small, "small");
    bench.write("small.txt", "small, edited");
    bench.fake.fire_entry(&bench.root, "small.txt");
    bench.wait_text(small, "small, edited");
    assert_eq!(bench.last(huge).status, DocumentStatus::Loading);

    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    bench.wait_text(huge, "imagine a gigabyte");
}

#[test]
fn text_the_wire_cannot_address_is_too_large_and_is_not_read() {
    let bench = Bench::new();
    // Sparse: 4 GiB of nothing costs no disk and no time — unless it is read.
    let file = fs::File::create(bench.root.join("huge.bin")).unwrap();
    if file.set_len(u64::from(u32::MAX) + 1).is_err() {
        return; // a filesystem without sparse files
    }
    let state = bench.wait_status(bench.open_file(1, "huge.bin"), DocumentStatus::TooLarge);
    assert_eq!(state.size, u64::from(u32::MAX) + 1);
    assert!(state.body.is_none());
    let error = state.error.unwrap();
    assert_eq!(error.code, ErrorCode::TooLarge);
    let details = error.details.unwrap();
    assert_eq!((details.limit.as_deref(), details.max), (Some("wire_offset_u32"), Some(u64::from(u32::MAX))));
}

#[test]
fn an_unreadable_file_keeps_the_last_good_text_on_screen() {
    if unsafe { libc::geteuid() } == 0 {
        return; // root reads everything; there is no error to provoke
    }
    let bench = Bench::new();
    bench.write("a.txt", "good");
    let key = bench.open_file(1, "a.txt");
    let ready = bench.wait_status(key, DocumentStatus::Ready);

    let path = bench.root.join("a.txt");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    bench.fake.fire_entry(&bench.root, "a.txt");
    let failed = bench.wait_status(key, DocumentStatus::Error);
    // No body means "keep the one you have", under the revision it has.
    assert!(failed.body.is_none());
    assert_eq!(failed.revision, ready.revision);
    assert_eq!(failed.error.unwrap().message.as_deref(), Some("permission_denied"));
    assert_eq!(failed.size, ready.size);

    let before = bench.seen.of(key).len();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    bench.fake.fire_entry(&bench.root, "a.txt");
    let back =
        bench.seen.wait_from(key, before, "ready again", |s| (s.status == DocumentStatus::Ready).then(|| s.clone()));
    assert_eq!(back.revision, ready.revision, "the same content is the same revision");
    assert!(back.body.is_none() && back.error.is_none());
}

#[test]
fn a_client_that_goes_away_takes_its_documents_and_folders_with_it() {
    let bench = Bench::new();
    bench.write("a.txt", "a");
    let mine = bench.open_file(1, "a.txt");
    let theirs = DocKey { client: 2, document: 1 };
    bench.docs.open(theirs, bench.file_source("a.txt"), None).unwrap();
    bench.docs.watch_directory(2, &bench.root, "".as_ref(), Arc::new(|| {})).unwrap();
    bench.wait_status(mine, DocumentStatus::Ready);
    bench.wait_status(theirs, DocumentStatus::Ready);
    bench.settle();
    let live = bench.fake.live();

    bench.docs.close_client(2);
    assert!(bench.fake.live() < live);
    assert!(bench.docs.captured(theirs, 1).is_none());
    assert!(bench.docs.captured(mine, 1).is_some(), "the other connection's document is untouched");

    bench.write("a.txt", "b");
    let before = bench.seen.of(theirs).len();
    bench.fake.fire_entry(&bench.root, "a.txt");
    bench.wait_text(mine, "b");
    assert_eq!(bench.seen.of(theirs).len(), before);
}
