use wl_session::{load, save, Session, Tab, Window};

fn sample(n_tabs: usize) -> Session {
    let tabs: Vec<Tab> = (0..n_tabs)
        .map(|i| Tab {
            id: i as u64,
            url: format!("https://example.org/page/{i}"),
            title: format!("Page {i}"),
            pinned: i % 5 == 0,
            discarded: i % 3 == 0,
        })
        .collect();
    Session::new(vec![Window { tabs, active: 0 }])
}

#[test]
fn roundtrip_preserves_session() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    let s = sample(50);
    save(&s, &path).unwrap();
    let loaded = load(&path).unwrap();
    assert_eq!(loaded.tab_count(), 50);
    assert_eq!(loaded.windows.len(), 1);
    assert_eq!(loaded.windows[0].tabs[2].url, "https://example.org/page/2");
    assert!(loaded.saved_at > 0);
}

#[test]
fn corrupted_or_future_format_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    // save() always stamps the current format version, so craft a "future"
    // file by hand to exercise the loader's version guard.
    std::fs::write(&path, r#"{"version":999,"windows":[],"saved_at":1}"#).unwrap();
    assert!(load(&path).is_err());
}

#[test]
fn save_is_atomic_no_tmp_left_behind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    save(&sample(5), &path).unwrap();
    assert!(path.exists());
    assert!(!path.with_extension("tmp").exists());
}

#[test]
fn compressed_container_format() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    save(&sample(20), &path).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.len() > 12);
    assert_eq!(&bytes[..8], b"WLSE0001", "container magic missing");
}

#[test]
fn legacy_plain_json_files_still_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    let s = sample(3);
    let json = serde_json::to_vec(&s).unwrap();
    std::fs::write(&path, &json).unwrap();
    let loaded = load(&path).unwrap();
    assert_eq!(loaded.tab_count(), 3);
}
