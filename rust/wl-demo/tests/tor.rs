//! A window that hides your address, which is one for a whole process: so this is a program of
//! its own, with one test. Add-ons never run there, and SponsorBlock isn't asked.

use std::sync::Arc;

use wl_demo::{Request, SbState};

#[test]
fn a_window_that_hides_your_address_has_no_add_ons_and_asks_sponsorblock_nothing() {
    let data = std::env::temp_dir().join(format!("wolflite-tor-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(data.join("addons/ff-1")).unwrap();
    std::env::set_var("WOLFLITE_DATA_DIR", &data);
    std::fs::write(data.join("addons.json"), r#"[{"key":"ff-1","on":true,"private_for":"1.0","engine_id":"abc","version":"1.0"}]"#).unwrap();
    std::fs::write(data.join("addons/ff-1/manifest.json"), r#"{"manifest_version":3,"name":"X","version":"1.0"}"#).unwrap();
    // A normal window has looked this one up, and wrote that down.
    let video = "dQw4w9WgXcQ";
    let known = SbState::new();
    let segments = wl_sponsorblock::client::parse_prefix_response(&format!(r#"[{{"videoID":"{video}","segments":[{{"segment":[1.0,20.0],"category":"sponsor","actionType":"skip","UUID":"u"}}]}}]"#)).unwrap();
    known.cache.lock().unwrap().put(&wl_sponsorblock::hash_prefix(video, 4), segments, wl_sponsorblock::now_unix());
    known.cache.lock().unwrap().save(&data.join("sb-cache.json")).unwrap();
    assert_eq!(SbState::new().cache.lock().unwrap().len(), 1, "it is read in a normal window");

    wl_demo::go_private(1, None);
    wl_demo::tor::use_port(9);
    let server = wl_demo::in_process(None, false);
    let list: serde_json::Value = serde_json::from_slice(&server.answer(&Request::new("/api/addons")).body).unwrap();
    assert_eq!((list["addons"].as_array().unwrap().len(), &list["tor"]), (0, &true.into()));
    assert!(server.addons().is_empty(), "the engine gets none");

    let (tab, token) = (server.first_tabs()[0].1, server.first_tabs()[0].3.clone());
    let ask = |v: &str| {
        let r = server.answer(&Request::from_page(format!("/api/sb/decision?tab_id={tab}&tok={token}&video={v}&t=5"), "https://www.youtube.com"));
        serde_json::from_slice::<serde_json::Value>(&r.body).unwrap()
    };
    for v in [video, "aaaaaaaaaaa"] {
        assert_eq!(ask(v), serde_json::json!({ "action": "none", "reason": "off" }), "{v}");
    }

    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let sb = Arc::new(SbState { client: wl_sponsorblock::SbClient::with_endpoint(format!("http://{}", l.local_addr().unwrap())), ..SbState::new() });
    assert_eq!(sb.cache.lock().unwrap().len(), 0, "what was watched in normal windows isn't known here");
    assert!(!sb.lookup_soon("aaaaaaaaaaa"));
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(l.accept().is_err(), "nothing was asked");
    let _ = std::fs::remove_dir_all(data);
}
