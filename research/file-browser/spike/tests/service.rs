use molf_files_spike::{
    fs::Root,
    model::{Listing, Requests},
    watch::Interests,
    wire::*,
};
use std::{
    fs,
    os::unix::{ffi::OsStringExt, fs::symlink},
    path::Path,
    sync::{Arc, atomic::AtomicBool, mpsc},
};
use tempfile::tempdir;

#[test]
fn pages_refuse_mixed_revisions_and_sort_directories_first() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("a"), "a").unwrap();
    fs::create_dir(dir.path().join("z")).unwrap();
    let root = Root::new(dir.path()).unwrap();
    let first = root.list(Path::new(""), 0, None, 1).unwrap();
    assert!(first.entries[0].directory);
    assert_eq!(first.next, Some(1));
    fs::write(dir.path().join("b"), "b").unwrap();
    assert_eq!(
        root.list(Path::new(""), 1, Some(first.revision), 1)
            .unwrap_err(),
        Fault::Changed
    );
}
#[test]
fn external_links_parent_traversal_and_fifo_are_not_read() {
    let dir = tempdir().unwrap();
    let outside = tempdir().unwrap();
    fs::write(outside.path().join("secret"), "secret").unwrap();
    symlink(outside.path().join("secret"), dir.path().join("out")).unwrap();
    let root = Root::new(dir.path()).unwrap();
    assert_eq!(root.read(Path::new("out")).unwrap_err(), Fault::OutsideRoot);
    assert_eq!(
        root.read(Path::new("../secret")).unwrap_err(),
        Fault::OutsideRoot
    );
    let fifo =
        std::ffi::CString::new(dir.path().join("pipe").as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    assert_eq!(
        root.read(Path::new("pipe")).unwrap_err(),
        Fault::Unsupported
    );
}
#[test]
fn internal_links_work_and_ancestor_links_cannot_expand() {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("nested")).unwrap();
    fs::write(dir.path().join("text"), "hello").unwrap();
    symlink("text", dir.path().join("link")).unwrap();
    symlink("..", dir.path().join("nested/back")).unwrap();
    let root = Root::new(dir.path()).unwrap();
    assert_eq!(root.read(Path::new("link")).unwrap().text, "hello");
    assert!(!root.list(Path::new("nested"), 0, None, 10).unwrap().entries[0].accessible);
}
#[test]
fn names_round_trip_without_lossy_file_operations() {
    let dir = tempdir().unwrap();
    let name = std::ffi::OsString::from_vec(vec![b'a', 0xff]);
    fs::write(dir.path().join(&name), "exact").unwrap();
    let root = Root::new(dir.path()).unwrap();
    let page = root.list(Path::new(""), 0, None, 10).unwrap();
    let wire = serde_json::to_string(&page).unwrap();
    let page: Page = serde_json::from_str(&wire).unwrap();
    assert_eq!(
        root.read(&page.entries[0].path.path()).unwrap().text,
        "exact"
    );
}
#[test]
fn text_revision_changes_even_when_git_status_would_not() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("a"), "one").unwrap();
    let root = Root::new(dir.path()).unwrap();
    let a = root.read(Path::new("a")).unwrap();
    fs::write(dir.path().join("tmp"), "two").unwrap();
    fs::rename(dir.path().join("tmp"), dir.path().join("a")).unwrap();
    let b = root.read(Path::new("a")).unwrap();
    assert_ne!(a.revision, b.revision);
    assert_eq!(b.text, "two");
}
#[test]
fn binary_invalid_and_missing_remain_distinct() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("binary"), [0]).unwrap();
    fs::write(dir.path().join("invalid"), [255]).unwrap();
    let root = Root::new(dir.path()).unwrap();
    for (name, expected) in [
        ("binary", Fault::Binary),
        ("invalid", Fault::InvalidEncoding),
        ("missing", Fault::Missing),
    ] {
        assert_eq!(root.read(Path::new(name)).unwrap_err(), expected);
    }
}
#[test]
fn closed_replaced_and_old_root_requests_cannot_reopen_views() {
    let mut requests = Requests::default();
    let old = requests.issue(1);
    let new = requests.issue(1);
    assert_eq!(requests.accept(old, 0), None);
    assert_eq!(requests.accept(new, 0), Some(1));
    let closed = requests.issue(2);
    requests.close(2);
    assert_eq!(requests.accept(closed, 0), None);
    let root = requests.issue(3);
    requests.reset();
    assert_eq!(requests.accept(root, 0), None);
}
#[test]
fn listing_rejects_an_unrelated_continuation() {
    let mut list = Listing::default();
    list.apply(
        0,
        Page {
            entries: vec![],
            revision: 1,
            next: Some(1),
            total: 2,
        },
    )
    .unwrap();
    assert_eq!(
        list.apply(
            1,
            Page {
                entries: vec![],
                revision: 2,
                next: None,
                total: 2
            }
        ),
        Err(Fault::Changed)
    );
}
#[test]
fn subscriptions_share_watches_and_last_owner_releases_them() {
    let dir = tempdir().unwrap();
    let (tx, _rx) = mpsc::sync_channel(1);
    let mut interests = Interests::new(tx, Arc::new(AtomicBool::new(false))).unwrap();
    interests.add(1, dir.path().to_path_buf());
    interests.add(2, dir.path().to_path_buf());
    assert_eq!(interests.watch_count(), 1);
    interests.remove(1);
    assert_eq!(interests.watch_count(), 1);
    interests.remove(2);
    assert_eq!(interests.watch_count(), 0);
}
