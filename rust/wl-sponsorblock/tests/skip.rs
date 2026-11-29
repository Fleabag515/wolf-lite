use wl_sponsorblock::{active_segment, next_segment_start, Category, Segment};

fn seg(category: Category, start: f64, end: f64) -> Segment {
    Segment { category, start, end }
}

#[test]
fn skips_inside_segment_only() {
    let segments = vec![seg(Category::Sponsor, 10.0, 42.0)];
    assert!(active_segment(&segments, 5.0).is_none()); // before
    assert!(active_segment(&segments, 41.9).is_some()); // inside
    assert!(active_segment(&segments, 42.0).is_none()); // end is exclusive
    assert!(active_segment(&segments, 100.0).is_none()); // after
}

#[test]
fn skip_target_is_segment_end() {
    let segments = vec![seg(Category::SelfPromo, 30.0, 75.5)];
    let t = next_segment_start(&segments, 31.0).unwrap();
    assert!((t - 75.5).abs() < f64::EPSILON);
    assert!(next_segment_start(&segments, 20.0).is_none());
}

#[test]
fn overlapping_segments_pick_earliest_start() {
    let segments = vec![
        seg(Category::Interaction, 10.0, 20.0),
        seg(Category::Sponsor, 12.0, 18.0),
    ];
    let hit = active_segment(&segments, 13.0).unwrap();
    assert_eq!(hit.category, Category::Interaction); // starts at 10.0 < 12.0
}

#[test]
fn categories_roundtrip_wire_names() {
    for c in [
        Category::Sponsor,
        Category::SelfPromo,
        Category::Interaction,
        Category::Intro,
        Category::Outro,
        Category::Preview,
        Category::MusicOfftopic,
        Category::Filler,
    ] {
        let wire = c.as_str();
        let json = serde_json::to_string(&c).unwrap();
        let back: Category = serde_json::from_str(&json).unwrap();
        assert_eq!(back.as_str(), wire);
    }
}
