use wl_adblock::{BlockingSettings, FilterList};

#[test]
fn defaults_roundtrip_through_json() {
    let s = BlockingSettings::default();
    let json = serde_json::to_string(&s).unwrap();
    let back: BlockingSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(back, s);
    assert!(back.lists.len() >= 2);
    assert!(back.lists.iter().all(|l| l.enabled));
}

#[test]
fn exceptions_disable_blocking_for_site() {
    let s = BlockingSettings {
        exceptions: vec!["example.org".into()],
        ..BlockingSettings::default()
    };
    assert!(!s.blocks("example.org"));
    assert!(s.blocks("other.org"));
}

#[test]
fn partial_settings_deserialize_with_defaults() {
    let back: BlockingSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(back, BlockingSettings::default());
}

#[test]
fn list_ids_are_stable() {
    let lists: Vec<String> = BlockingSettings::default()
        .lists
        .into_iter()
        .map(|FilterList { id, .. }| id)
        .collect();
    assert_eq!(lists, vec!["easylist", "easyprivacy", "ublock-filters"]);
}
