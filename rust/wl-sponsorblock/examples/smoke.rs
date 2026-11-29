//! Manual smoke test against the live SponsorBlock API — validates the
//! k-anonymity hash-prefix path end-to-end.
//! Run: cargo run -p wl-sponsorblock --example smoke

fn main() {
    let client = wl_sponsorblock::SbClient::new();
    let video = "dQw4w9WgXcQ"; // known video with community segments
    let (prefix, videos) = match client.fetch_segments(video) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("fetch failed: {e:?}");
            std::process::exit(1);
        }
    };
    println!("hash prefix: {prefix}");
    println!("videos sharing prefix: {}", videos.len());
    for v in &videos {
        for s in &v.segments {
            println!(
                "  {} [{}] {} {:.1}s → {:.1}s ({})",
                v.video_id,
                s.category.as_str(),
                s.action.as_str(),
                s.start,
                s.end,
                s.uuid
            );
        }
    }
}
