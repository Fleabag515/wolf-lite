use wl_sponsorblock::{ActionType, Category, Segment, SkipConfig};

fn seg(cat: Category, start: f64, end: f64) -> Segment {
    Segment::new("u", cat, ActionType::Skip, start, end)
}

#[test]
fn skips_inside_segment_only() {
    let cfg = SkipConfig::default();
    let segments = vec![seg(Category::Sponsor, 10.0, 42.0)];
    assert!(wl_sponsorblock::active_skip_segment(&segments, 5.0, &cfg).is_none());
    assert!(wl_sponsorblock::active_skip_segment(&segments, 41.9, &cfg).is_some());
    assert!(wl_sponsorblock::active_skip_segment(&segments, 42.0, &cfg).is_none()); // end exclusive
    assert!(wl_sponsorblock::active_skip_segment(&segments, 100.0, &cfg).is_none());
}

#[test]
fn skip_target_is_segment_end() {
    let cfg = SkipConfig::default();
    let segments = vec![seg(Category::SelfPromo, 30.0, 75.5)];
    let t = wl_sponsorblock::next_skip_target(&segments, 31.0, &cfg).unwrap();
    assert!((t - 75.5).abs() < 1e-9);
    assert!(wl_sponsorblock::next_skip_target(&segments, 20.0, &cfg).is_none());
}

#[test]
fn overlapping_segments_pick_earliest_start() {
    let cfg = SkipConfig::default();
    let segments = vec![
        seg(Category::Interaction, 10.0, 20.0),
        seg(Category::Sponsor, 12.0, 18.0),
    ];
    let hit = wl_sponsorblock::active_skip_segment(&segments, 13.0, &cfg).unwrap();
    assert_eq!(hit.category, Category::Interaction); // starts 10.0 < 12.0
}

#[test]
fn disabled_category_never_skips() {
    let cfg = SkipConfig::default();
    assert!(!cfg.enabled.contains(&Category::Filler)); // wiki: not by default
    let segments = vec![seg(Category::Filler, 0.0, 100.0)];
    assert!(wl_sponsorblock::active_skip_segment(&segments, 50.0, &cfg).is_none());

    let opt_in = SkipConfig {
        enabled: [Category::Filler].into_iter().collect(),
    };
    assert!(wl_sponsorblock::active_skip_segment(&segments, 50.0, &opt_in).is_some());
}

#[test]
fn mute_action_does_not_skip() {
    let cfg = SkipConfig::default();
    let segments = vec![Segment::new(
        "m",
        Category::SelfPromo,
        ActionType::Mute,
        10.0,
        20.0,
    )];
    assert!(wl_sponsorblock::active_skip_segment(&segments, 15.0, &cfg).is_none());
    assert!(wl_sponsorblock::active_mute_segment(&segments, 15.0, &cfg).is_some());
}

#[test]
fn full_video_action_is_never_a_skip_candidate() {
    let cfg = SkipConfig::default();
    let segments = vec![Segment::new(
        "f",
        Category::ExclusiveAccess,
        ActionType::Full,
        0.0,
        0.0,
    )];
    assert!(wl_sponsorblock::active_skip_segment(&segments, 30.0, &cfg).is_none());
}

#[test]
fn upcoming_skip_start_aheads_of_playhead() {
    let cfg = SkipConfig::default();
    let segments = vec![seg(Category::Sponsor, 100.0, 120.0)];
    assert_eq!(
        wl_sponsorblock::next_upcoming_skip_start(&segments, 50.0, &cfg),
        Some(100.0)
    );
    // inside segment: no *upcoming* start (already active)
    assert_eq!(
        wl_sponsorblock::next_upcoming_skip_start(&segments, 110.0, &cfg),
        None
    );
}

#[test]
fn unknown_categories_parse_into_other() {
    let c = Category::parse("brand_new_category_from_server");
    assert_eq!(c, Category::Other("brand_new_category_from_server".into()));
    assert_eq!(Category::parse("music_offtopic"), Category::MusicOfftopic);
    let a = ActionType::parse("brand_new_action");
    assert_eq!(a, ActionType::Other("brand_new_action".into()));
}
