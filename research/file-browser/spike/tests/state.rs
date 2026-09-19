use molf_files_spike::{state::*, wire::PathBytes};
#[test]
fn writer_flushes_latest_metadata_and_no_content() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("windows.json");
    let writer = Writer::new(path.clone());
    for id in 1..=100 {
        let state = SavedWorkspace {
            version: 1,
            root: PathBytes::new("/project"),
            expanded: vec![],
            documents: vec![SavedDocument {
                id,
                root: PathBytes::new("/project"),
                path: PathBytes::new("README.md"),
                scroll: [0., -60.],
            }],
            dock: serde_json::json!({}),
            files_visible: true,
        };
        writer.submit(serde_json::to_vec(&state).unwrap());
    }
    drop(writer);
    let state = load(&path).unwrap().unwrap();
    assert_eq!(state.documents[0].id, 100);
    assert_eq!(state.documents[0].scroll, [0., -60.]);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}
#[test]
fn future_or_corrupt_state_is_not_modified_by_loading() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("windows.json");
    for bytes in [
        b"{broken".as_slice(),
        br#"{"version":2,"root":[],"expanded":[],"documents":[],"dock":{},"files_visible":true}"#,
    ] {
        std::fs::write(&path, bytes).unwrap();
        assert!(load(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}
