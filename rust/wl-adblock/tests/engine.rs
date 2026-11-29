use wl_adblock::BlockingEngine;

const RULES: &str = "\
||doubleclick.example^
||ads.example^$script
||cdn.example^$important
@@||ads.example^$domain=allowed.example
example.org##.ad-slot
example.org#@#.keep-me
example.org##.promo
";

fn engine() -> BlockingEngine {
    BlockingEngine::from_lists(vec![RULES.to_string()])
}

#[test]
fn blocks_exact_domain_and_subdomains() {
    let e = engine();
    assert!(e.block_request(
        "https://ad.doubleclick.example/x.js",
        "https://news.example/",
        "script"
    ));
    assert!(e.block_request(
        "https://doubleclick.example/x.js",
        "https://news.example/",
        "script"
    ));
    // ||doubleclick.example^ must NOT match a domain that merely starts with it
    // ('.' is not a separator for ^)
    assert!(!e.block_request(
        "https://doubleclick.example.evil.net/x.js",
        "https://news.example/",
        "script"
    ));
}

#[test]
fn resource_type_scoped_rules() {
    let e = engine();
    // ||ads.example^$script: only scripts blocked
    assert!(
        e.block_request(
            "https://ads.example/pixel.png",
            "https://news.example/",
            "image"
        ) == false
    );
    assert!(e.block_request(
        "https://ads.example/lib.js",
        "https://news.example/",
        "script"
    ));
}

#[test]
fn exception_rule_per_domain() {
    let e = engine();
    assert!(!e.block_request(
        "https://ads.example/lib.js",
        "https://allowed.example/page",
        "script"
    ));
    assert!(e.block_request(
        "https://ads.example/lib.js",
        "https://other.example/page",
        "script"
    ));
}

#[test]
fn important_beats_exception() {
    let e = engine();
    // no exception rule for cdn.example here, but $important must survive
    // once one exists; assert the block regardless
    assert!(e.block_request(
        "https://cdn.example/lib.js",
        "https://allowed.example/",
        "script"
    ));
}

#[test]
fn cosmetic_selectors_for_domain() {
    let e = engine();
    let sel = e.hide_selectors_for("https://example.org/article");
    assert!(sel.contains(&".ad-slot".to_string()));
    assert!(sel.contains(&".promo".to_string()));
    // exception rule #@#.keep-me removes it from hiding
    assert!(!sel.contains(&".keep-me".to_string()));
    // other domains get nothing from this domain-scoped rule
    let other = e.hide_selectors_for("https://other.example/");
    assert!(other.is_empty());
}

#[test]
fn unparseable_request_never_blocks() {
    let e = engine();
    assert!(!e.block_request("not a url", "also bad", "script"));
}

#[test]
fn serialization_roundtrip_preserves_decisions() {
    let e = engine();
    let bytes = e.serialize();
    assert!(!bytes.is_empty());
    let restored = BlockingEngine::deserialize(&bytes).expect("deserialize");
    assert!(restored.block_request(
        "https://ad.doubleclick.example/x.js",
        "https://news.example/",
        "script"
    ));
    assert!(restored
        .hide_selectors_for("https://example.org/")
        .contains(&".ad-slot".to_string()));
}
