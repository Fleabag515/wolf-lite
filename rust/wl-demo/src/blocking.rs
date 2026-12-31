//! What WolfLite blocks: requests to the big ad and tracking networks. The web engine is
//! told, and stops them before they are made: on Windows in wolf-shell/src/blocking.rs, on
//! Linux with a content filter WebKit runs itself.
//!
//! Not on YouTube: it looks for blockers, and its ads are the YouTube script's job. There
//! only what the page fetches behind the scenes is stopped, not the scripts it asks for.

use std::sync::LazyLock;

const LIST: &str = include_str!("../assets/ad-networks.txt");

/// The networks: a site, or a site and a path with * in it. (The list is read once: on
/// Windows this is asked at every request.)
pub fn networks() -> impl Iterator<Item = &'static str> {
    static NETWORKS: LazyLock<Vec<&str>> = LazyLock::new(|| LIST.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect());
    NETWORKS.iter().copied()
}

/// The host of an address, in small letters.
pub fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority); // without user:pass@
    host.split(':').next().unwrap_or(host).trim_end_matches('.').to_ascii_lowercase()
}

/// Is `host` this site or one under it?
pub fn within(host: &str, site: &str) -> bool {
    host.strip_suffix(site).is_some_and(|before| before.is_empty() || before.ends_with('.'))
}

fn like(text: &str, pattern: &str) -> bool {
    let (first, rest) = pattern.split_once('*').unwrap_or((pattern, ""));
    if !pattern.contains('*') {
        return text == pattern;
    }
    text.strip_prefix(first).is_some_and(|t| rest.is_empty() || t.char_indices().any(|(i, _)| like(&t[i..], rest)))
}

/// Does this address belong to one of them?
pub fn is_network(url: &str) -> bool {
    let host = host(url);
    let path = url.split_once("://").map_or("", |(_, r)| r.find(['/', '?']).map_or("", |i| &r[i..]));
    networks().any(|n| match n.split_once('/') {
        None => within(&host, n),
        Some((site, _)) => host == site && like(path, &n[site.len()..]),
    })
}

pub fn is_youtube(page: &str) -> bool {
    within(&host(page), "youtube.com")
}

/// Should a request that `page` makes be stopped? `behind_the_scenes`: by a script of the
/// page (fetch and the like), not for a part of the page. A site's own requests never are.
pub fn stops(url: &str, page: &str, behind_the_scenes: bool) -> bool {
    is_network(url) && !same_site(&host(url), &host(page)) && (behind_the_scenes || !is_youtube(page))
}

/// Good enough here: their last two parts are the same.
pub fn same_site(a: &str, b: &str) -> bool {
    let last = |h: &str| h.rsplit('.').take(2).map(str::to_string).collect::<Vec<_>>();
    last(a) == last(b)
}

/// Address patterns for WebView2 that hold everything `is_network` says yes to (and a
/// little more: ask it).
pub fn patterns() -> impl Iterator<Item = String> {
    networks().map(|n| if n.contains('/') { format!("*://{n}") } else { format!("*://*{n}/*") })
}

/// The same as rules for WebKit. `off`: sites on which nothing is blocked.
pub fn webkit_rules(off: &[String]) -> String {
    let re = |n: &str| {
        let text = n.replace('.', "\\.").replace('?', "\\?").replace('*', ".*");
        match n.split_once('/') {
            None => format!("^https?://([^/]+\\.)?{text}[:/]"),
            Some(_) => format!("^https?://{text}"),
        }
    };
    let youtube = "^https?://([^/]+\\.)?youtube\\.com[:/]";
    let mut rules: Vec<_> = networks()
        .flat_map(|n| {
            [
                serde_json::json!({ "trigger": { "url-filter": re(n), "load-type": ["third-party"], "unless-top-url": [youtube] }, "action": { "type": "block" } }),
                serde_json::json!({ "trigger": { "url-filter": re(n), "load-type": ["third-party"], "resource-type": ["raw"], "if-top-url": [youtube] }, "action": { "type": "block" } }),
            ]
        })
        .collect();
    // Whether a new window may open is said by popups.rs, which also tells you about it.
    rules.push(serde_json::json!({ "trigger": { "url-filter": ".*", "resource-type": ["popup"] }, "action": { "type": "ignore-previous-rules" } }));
    let off: Vec<_> = off.iter().map(|s| s.trim().trim_start_matches("www.").to_ascii_lowercase()).filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))).map(|s| format!("^https?://([^/]+\\.)?{}[:/]", s.replace('.', "\\."))).collect();
    if !off.is_empty() {
        rules.push(serde_json::json!({ "trigger": { "url-filter": ".*", "if-top-url": off }, "action": { "type": "ignore-previous-rules" } }));
    }
    serde_json::Value::Array(rules).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_to_the_networks_are_stopped_and_nothing_that_only_looks_like_one() {
        let page = "https://news.example/story";
        for u in ["https://doubleclick.net/x", "https://ad.g.doubleclick.net/x?y", "http://WWW.Google-Analytics.com:80/collect", "https://www.facebook.com/tr/?id=1", "https://www.facebook.com/tr?id=1", "https://connect.facebook.net/en_US/fbevents.js?v=2", "https://bat.bing.com./bat.js", "https://www.google.com/pagead/1p"] {
            assert!(stops(u, page, false), "{u}");
        }
        for u in [
            "https://notdoubleclick.net/", "https://doubleclick.net.evil.example/", "https://news.example/?u=https://doubleclick.net/a", "https://user@news.example/doubleclick.net/",
            "https://connect.facebook.net/en_US/sdk.js", "https://www.facebook.com/trending", "https://www.google.com/search?q=pagead", "https://www.bing.com/", "https://cdn.news.example/a.js",
        ] {
            assert!(!stops(u, page, false), "{u}");
        }
        assert!(!stops("https://static.hotjar.com/a.js", "https://www.hotjar.com/", false), "a site's own");
    }

    #[test]
    fn youtube_gets_the_scripts_it_looks_for() {
        for page in ["https://www.youtube.com/watch?v=x", "https://music.youtube.com/"] {
            assert!(!stops("https://static.doubleclick.net/instream/ad_status.js", page, false));
            assert!(stops("https://googleads.g.doubleclick.net/pagead/id", page, true));
        }
        assert!(stops("https://static.doubleclick.net/instream/ad_status.js", "https://youtube.com.evil.example/", false));
    }

    #[test]
    fn the_engines_patterns_hold_every_network_and_the_list_is_clean() {
        let wild = |p: &str, u: &str| like(u, p);
        let all: Vec<_> = patterns().collect();
        assert!(all.len() > 100);
        for n in networks() {
            assert!(n == n.to_ascii_lowercase() && !n.contains(' ') && !n.starts_with("www.") | n.contains('/'), "{n}");
            let u = if n.contains('/') { format!("https://{}", n.replace('*', "x")) } else { format!("https://a.{n}/x") };
            assert!(is_network(&u) && all.iter().any(|p| wild(p, &u)), "{u}");
        }
        let mut seen = std::collections::HashSet::new();
        assert!(networks().all(|n| seen.insert(n)), "each once");
    }

    #[test]
    fn webkit_gets_valid_rules_with_the_sites_that_are_let_off_last() {
        let v: serde_json::Value = serde_json::from_str(&webkit_rules(&["www.Shop.example".into(), "a b\"c".into()])).unwrap();
        let rules = v.as_array().unwrap();
        assert_eq!(rules.len(), networks().count() * 2 + 2);
        assert_eq!(rules[0]["trigger"]["url-filter"], "^https?://([^/]+\\.)?doubleclick\\.net[:/]");
        assert_eq!(rules.last().unwrap()["trigger"]["if-top-url"], serde_json::json!(["^https?://([^/]+\\.)?shop\\.example[:/]"]));
        assert_eq!(rules[rules.len() - 2]["trigger"]["resource-type"], serde_json::json!(["popup"]));
        assert_eq!(webkit_rules(&[]).matches("ignore-previous-rules").count(), 1);
    }
}
