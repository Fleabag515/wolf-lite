use wl_session::{decompress, parse_sessionstore, Session, Tab, Window, FORMAT_VERSION};

fn fx_session_json() -> String {
    serde_json::json!({
        "windows": [{
            "tabs": [
                {"entries": [{"url": "https://a.example/", "title": "A"}], "index": 1,
                 "pinned": true, "hidden": false},
                {"entries": [
                    {"url": "https://old.example/", "title": "Old"},
                    {"url": "https://b.example/", "title": "B"}],
                 "index": 2, "pinned": false, "hidden": false},
                {"entries": [{"url": "https://c.example/", "title": "C"}], "index": 1,
                 "pinned": false, "hidden": true}
            ]
        }]
    })
    .to_string()
}

#[test]
fn mozls4_magic_is_enforced() {
    assert!(decompress(b"notmozlz4data").is_err());
    assert!(decompress(b"mozLz40\0xxx").is_err()); // too short for header+size
}

#[test]
fn mozls4_roundtrip_via_lz4_flex() {
    let json = fx_session_json();
    let size = json.len() as u32;
    let mut raw = Vec::new();
    raw.extend_from_slice(b"mozLz40\0");
    raw.extend_from_slice(&size.to_le_bytes());
    raw.extend_from_slice(&lz4_flex::block::compress(json.as_bytes()));

    let session = wl_session::import_sessionstore(&raw).expect("import");
    assert_eq!(session.windows.len(), 1);
    assert_eq!(session.windows[0].tabs.len(), 3);

    // Tab 2 shows the *current* entry (index=2 → second entry), not back history.
    assert_eq!(session.windows[0].tabs[1].url, "https://b.example/");
    // pinned/hidden map through
    assert!(session.windows[0].tabs[0].pinned);
    assert!(session.windows[0].tabs[2].discarded);
    // active = first non-hidden tab
    assert_eq!(session.windows[0].active, 0);
}

#[test]
fn parse_handles_missing_fields_and_empty_tabs() {
    let session = parse_sessionstore(r#"{"windows":[{"tabs":[{"entries":[]}]},{}]}"#).unwrap();
    // Tab with no entries is skipped; window with no tabs still present.
    assert_eq!(session.windows.len(), 2);
    assert!(session.windows[0].tabs.is_empty());
    assert!(session.windows[1].tabs.is_empty());
}

#[test]
fn model_version_stays_current() {
    let s = Session::new(vec![Window {
        tabs: vec![Tab {
            id: 0,
            url: "https://x.example/".into(),
            title: "X".into(),
            pinned: false,
            discarded: false,
        }],
        active: 0,
    }]);
    assert_eq!(s.version, FORMAT_VERSION);
}
