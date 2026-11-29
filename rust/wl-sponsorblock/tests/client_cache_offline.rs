use wl_sponsorblock::{
    cache::now_unix, hash_prefix, parse_prefix_response, segments_url, ActionType, Category,
    SbClient, Segment, SegmentCache, VideoSegments,
};

#[test]
fn hash_prefix_is_deterministic_sha256_hex() {
    // Well-known video ID; assert stability + known length, not a hardcoded
    // digest (implementation uses sha2 crate).
    let p1 = hash_prefix("dQw4w9WgXcQ", 4);
    let p2 = hash_prefix("dQw4w9WgXcQ", 4);
    assert_eq!(p1, p2);
    assert_eq!(p1.len(), 4);
    assert!(p1.chars().all(|c| c.is_ascii_hexdigit()));

    // Different videos hash differently.
    assert_ne!(hash_prefix("dQw4w9WgXcQ", 8), hash_prefix("jNQXAC9IVRw", 8));
}

#[test]
fn url_construction_matches_api_docs() {
    assert_eq!(
        segments_url("https://sponsor.ajay.app", "abcd"),
        "https://sponsor.ajay.app/api/skipSegments/abcd"
    );
    assert_eq!(
        segments_url("https://sponsor.ajay.app/", "abcd"),
        "https://sponsor.ajay.app/api/skipSegments/abcd" // trailing slash tolerated
    );
}

#[test]
fn prefix_response_parses_video_grouped_envelope() {
    // Shape verified live 2026-11-29: [{videoID, segments: [...]}]
    let body = r#"[
        {"videoID":"aaa","segments":[
            {"segment":[10,20],"category":"sponsor","actionType":"skip","UUID":"u1","videoDuration":300,"locked":0,"votes":2,"description":""},
            {"segment":[30,40],"category":"intro","actionType":"skip","UUID":"u2","videoDuration":300}
        ]},
        {"videoID":"bbb","segments":[
            {"segment":[0,15],"category":"selfpromo","actionType":"skip","UUID":"u3"}
        ]},
        {"videoID":"","segments":[]}
    ]"#;
    let videos = parse_prefix_response(body).unwrap();
    assert_eq!(videos.len(), 2); // empty videoID dropped
    let aaa = videos.iter().find(|v| v.video_id == "aaa").unwrap();
    assert_eq!(aaa.segments.len(), 2);
    assert_eq!(aaa.segments[0].category, Category::Sponsor);
    assert_eq!(aaa.segments[0].uuid, "u1");
    let bbb = videos.iter().find(|v| v.video_id == "bbb").unwrap();
    assert_eq!(bbb.segments[0].action, ActionType::Skip);
}

#[test]
fn cache_roundtrip_and_ttl() {
    let mut cache = SegmentCache::new();
    let video = "dQw4w9WgXcQ";
    let prefix = hash_prefix(video, 4);
    let now = now_unix();

    cache.put(
        &prefix,
        vec![VideoSegments {
            video_id: video.to_string(),
            segments: vec![Segment::new(
                "u",
                Category::Sponsor,
                ActionType::Skip,
                5.0,
                9.0,
            )],
        }],
        now,
    );

    // Fresh within TTL
    assert!(cache.get_fresh(video, now + 3600, 86400).is_some());
    // Expired after TTL
    assert!(cache.get_fresh(video, now + 86400, 86400).is_none());
    // Different video sharing the prefix: not present for that video
    assert!(cache.get_fresh("jNQXAC9IVRw", now, 86400).is_none());

    // Persistence roundtrip
    let dir = std::env::temp_dir().join("wl-sb-cache-test");
    let path = dir.join("cache.json");
    cache.save(&path).unwrap();
    let loaded = SegmentCache::load(&path).unwrap();
    assert!(loaded.get_fresh(video, now + 3600, 86400).is_some());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn cache_prune_drops_expired_only() {
    let mut cache = SegmentCache::new();
    let now = now_unix();
    cache.put("aaaa", vec![], now);
    cache.put("bbbb", vec![], now - 10_000);
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.prune(now, 5_000), 1);
    assert_eq!(cache.len(), 1);
}

#[test]
fn offline_csv_ingestion() {
    let csv = "\
UUID,videoID,startTime,endTime,votes,category,actionType
uuid-1,vid_a,10.0,25.0,5,sponsor,skip
uuid-2,vid_a,30.0,45.0,3,interaction,skip
uuid-3,vid_b,0.0,12.5,10,selfpromo,skip
uuid-4,vid_c,notanumber,45.0,1,sponsor,skip
uuid-5,vid_c,50.0,40.0,1,sponsor,skip
";
    let (videos, skipped) = wl_sponsorblock::offline::parse_csv(csv);
    assert_eq!(skipped, 2); // non-numeric start + end <= start
    assert_eq!(videos.len(), 2);
    let a = videos.iter().find(|v| v.video_id == "vid_a").unwrap();
    assert_eq!(a.segments.len(), 2);
    assert_eq!(a.segments[0].uuid, "uuid-1");
    let b = videos.iter().find(|v| v.video_id == "vid_b").unwrap();
    assert_eq!(b.segments[0].end, 12.5);
}

#[test]
fn offline_csv_wrong_shape_yields_nothing() {
    let (videos, skipped) = wl_sponsorblock::offline::parse_csv("name,age\nalice,30\n");
    assert!(videos.is_empty());
    assert_eq!(skipped, 0);
}

// Real-network smoke test — run explicitly: cargo test -p wl-sponsorblock -- --ignored
#[test]
#[ignore = "network; validate k-anonymity endpoint manually"]
fn smoke_real_endpoint_hash_prefix_query() {
    let client = SbClient::new();
    let (prefix, videos) = client.fetch_segments("dQw4w9WgXcQ").expect("fetch");
    assert_eq!(prefix.len(), 4);
    println!("prefix {prefix} returned {} videos", videos.len());
    for v in &videos {
        println!(
            "  {} segments={} ({})",
            v.video_id,
            v.segments.len(),
            v.segments
                .first()
                .map(|s| s.category.as_str())
                .unwrap_or("?")
        );
    }
}
