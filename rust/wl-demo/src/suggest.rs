//! Address bar suggestions. What matches in your history, bookmarks and tabs is worked out
//! by [`wl_search::suggest`]; search predictions from the web come from [`web`], only when
//! that setting is on.

use crate::{bookmarks::Bookmark, HistoryEntry, TabInfo};
use wl_search::suggest::{Local, Mark, Tab, Visit};

/// Suggestions for `q` from history (newest first), bookmarks and open tabs.
pub fn local(q: &str, history: &[HistoryEntry], bookmarks: &[&Bookmark], tabs: &[TabInfo], now: u64) -> Local {
    let mut visits = history.iter().map(|h| Visit { title: &h.title, url: &h.url, ts: h.ts });
    let marks: Vec<Mark> = bookmarks.iter().map(|b| Mark { title: &b.title, url: &b.url }).collect();
    let tabs: Vec<Tab> = tabs.iter().filter(|t| !t.active).map(|t| Tab { id: t.id, title: &t.title, url: &t.url }).collect();
    wl_search::suggest::local(q, &mut visits, &marks, &tabs, now)
}

/// Search predictions from DuckDuckGo for what you typed, as their own little service:
/// only for text that is not an address, cached for the session, and with a short
/// time limit so a slow answer never holds up the local suggestions.
pub mod web {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Duration;

    static CACHE: Mutex<Option<HashMap<String, Vec<String>>>> = Mutex::new(None);

    /// Whether `q` should be sent at all: not empty, not an address, not huge.
    pub fn should_ask(q: &str) -> bool {
        let q = q.trim();
        if q.is_empty() || q.len() > 120 {
            return false;
        }
        let lower = q.to_ascii_lowercase();
        let looks_like_address = lower.contains("://")
            || lower.starts_with("localhost")
            || (!q.contains(' ') && {
                let host = q.split(['/', '?', '#', ':']).next().unwrap_or("");
                host.contains('.') && host.split('.').all(|p| !p.is_empty()) && host.rsplit('.').next().is_some_and(|tld| tld.chars().all(|c| c.is_ascii_alphabetic()) && tld.len() >= 2)
                    || host.chars().all(|c| c.is_ascii_digit() || c == '.') && host.contains('.')
            });
        !looks_like_address
    }

    /// DuckDuckGo's answer, `["query", ["suggestion", ...]]`, as a list.
    pub fn parse(body: &str, q: &str) -> Vec<String> {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return Vec::new() };
        let q = q.trim().to_lowercase();
        v.get(1)
            .and_then(|l| l.as_array())
            .map(|l| {
                l.iter()
                    .filter_map(|s| s.as_str())
                    .map(|s| s.chars().filter(|c| !c.is_control()).take(150).collect::<String>())
                    .filter(|s| !s.trim().is_empty() && s.to_lowercase() != q)
                    .take(6)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn suggestions(q: &str) -> Vec<String> {
        let q = q.trim();
        if !should_ask(q) {
            return Vec::new();
        }
        let key = q.to_lowercase();
        if let Some(hit) = CACHE.lock().unwrap().as_ref().and_then(|c| c.get(&key)) {
            return hit.clone();
        }
        // No cookies or anything about you: one plain request with just the text.
        let body = wl_net::get("https://duckduckgo.com/ac/")
            .query("q", q)
            .query("type", "list")
            .set("User-Agent", "WolfLite")
            .timeout(Duration::from_millis(1500))
            .call()
            .ok()
            .and_then(|r| r.into_string().ok());
        let Some(body) = body else { return Vec::new() };
        let list = parse(&body, q);
        let mut cache = CACHE.lock().unwrap();
        let cache = cache.get_or_insert_with(HashMap::new);
        if cache.len() > 500 {
            cache.clear();
        }
        cache.insert(key, list.clone());
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wl_search::suggest::{Autofill, Item};

    const NOW: u64 = 2_000_000_000;

    fn h(url: &str, title: &str, days_ago: u64) -> HistoryEntry {
        HistoryEntry { url: url.into(), title: title.into(), ts: NOW - days_ago * 86_400 }
    }
    fn tab(id: u64, url: &str, title: &str, active: bool) -> TabInfo {
        TabInfo { id, win: 1, url: url.into(), title: title.into(), active, split: false, asleep: false, title_url: String::new(), playing: None, there: true, going_to: None, going_since: None, icon: None, site_icon: Default::default() }
    }
    fn urls(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.url.as_str()).collect()
    }

    #[test]
    fn often_and_lately_visited_pages_rank_first() {
        let history = vec![
            h("https://example.com/rust-old", "Rust notes", 200),
            h("https://example.com/rust-new", "Rust notes", 1),
            h("https://example.com/rust-new", "Rust notes", 2),
            h("https://example.com/rust-once", "Rust notes", 1),
        ];
        let r = local("rust", &history, &[], &[], NOW);
        assert_eq!(urls(&r.pages), ["https://example.com/rust-new", "https://example.com/rust-once", "https://example.com/rust-old"]);
    }

    #[test]
    fn every_word_must_match_and_a_site_name_match_ranks_ahead() {
        let history = vec![
            h("https://blog.example/github-tips", "Tips for GitHub", 1),
            h("https://blog.example/github-tips", "Tips for GitHub", 1),
            h("https://github.com/rust-lang/rust", "rust-lang/rust", 30),
            h("https://news.example/", "Rust news", 1),
        ];
        let r = local("git rust", &history, &[], &[], NOW);
        assert_eq!(urls(&r.pages), ["https://github.com/rust-lang/rust"], "both words, in title or address");
        let r = local("github", &history, &[], &[], NOW);
        assert_eq!(r.pages[0].url, "https://github.com/rust-lang/rust", "the site whose name starts with it");
    }

    #[test]
    fn bookmarks_count_and_are_marked_and_local_pages_never_show() {
        let history = vec![h("http://127.0.0.1:8090/settings", "Settings", 0), h("wolf://localhost/settings", "Settings", 0), h("https://docs.example/a", "Docs A", 50)];
        let marks = Bookmark { title: "Docs B".into(), url: "https://docs.example/b".into(), ..Default::default() };
        let marks = vec![&marks];
        let r = local("docs", &history, &marks, &[], NOW);
        assert_eq!(urls(&r.pages), ["https://docs.example/b", "https://docs.example/a"]);
        assert_eq!(r.pages[0].kind, "bookmark");
        assert!(local("settings", &history, &[], &[], NOW).pages.is_empty());
    }

    #[test]
    fn other_open_tabs_are_offered_to_switch_to() {
        let tabs = vec![
            tab(1, "https://www.youtube.com/watch?v=x", "Space video - YouTube", false),
            tab(2, "https://www.youtube.com/", "YouTube", true),
            tab(3, "http://127.0.0.1:8090/start", "New Tab", false),
            tab(4, "wolf://localhost/history", "History of YouTube", false),
        ];
        let history = vec![h("https://www.youtube.com/watch?v=x", "Space video - YouTube", 1), h("https://www.youtube.com/feed", "Feed - YouTube", 1)];
        let r = local("youtube", &history, &[], &tabs, NOW);
        assert_eq!(r.tabs.len(), 1, "not the tab you are on, nor WolfLite's own pages");
        assert_eq!(r.tabs[0].tab_id, Some(1));
        assert_eq!(urls(&r.pages), ["https://www.youtube.com/feed"], "the open page is offered once, as its tab");
    }

    #[test]
    fn the_site_you_start_typing_is_completed_inline() {
        let history = vec![
            h("https://github.com/Fleabag515/wolf-lite", "wolf-lite", 1),
            h("https://github.com/", "GitHub", 1),
            h("https://www.gitlab.example/", "GitLab", 300),
            h("https://en.wikipedia.org/wiki/Wolf", "Wolf", 3),
        ];
        let a = local("git", &history, &[], &[], NOW).autofill.unwrap();
        assert_eq!(a, Autofill { text: "github.com/".into(), url: "https://github.com/".into() });
        let a = local("GI", &history, &[], &[], NOW).autofill.unwrap();
        assert_eq!(a.text, "GIthub.com/", "keeps what you typed as you typed it");
        let a = local("www.gitl", &history, &[], &[], NOW).autofill.unwrap();
        assert_eq!(a, Autofill { text: "www.gitlab.example/".into(), url: "https://www.gitlab.example/".into() });
        let a = local("https://en.w", &history, &[], &[], NOW).autofill.unwrap();
        assert_eq!(a.text, "https://en.wikipedia.org/");
        assert!(local("wolf", &history, &[], &[], NOW).autofill.is_none(), "only from the start of a site's name");
        assert!(local("git hub", &history, &[], &[], NOW).autofill.is_none(), "not once there is a space");
    }

    #[test]
    fn after_a_slash_the_address_is_completed_to_its_next_slash() {
        let history = vec![h("https://github.com/Fleabag515/wolf-lite/pulls", "Pulls", 1)];
        let a = local("github.com/Fl", &history, &[], &[], NOW).autofill.unwrap();
        assert_eq!(a, Autofill { text: "github.com/Fleabag515/".into(), url: "https://github.com/Fleabag515/".into() });
        let a = local("github.com/Fleabag515/wolf-lite/p", &history, &[], &[], NOW).autofill.unwrap();
        assert_eq!(a.url, "https://github.com/Fleabag515/wolf-lite/pulls");
    }

    #[test]
    fn the_completed_site_is_not_listed_twice() {
        let history = vec![h("https://github.com/", "GitHub", 1), h("https://github.com/x", "X on GitHub", 1)];
        let r = local("git", &history, &[], &[], NOW);
        assert_eq!(r.autofill.unwrap().url, "https://github.com/");
        assert_eq!(urls(&r.pages), ["https://github.com/x"]);
    }

    #[test]
    fn web_predictions_are_never_asked_for_addresses() {
        for q in ["how tall is a wolf", "rust", "weather tomorrow", "c++ vectors", "1.5 cups to ml"] {
            assert!(web::should_ask(q), "{q}");
        }
        for q in ["", "  ", "github.com", "github.com/x", "https://x", "http://intranet/page", "localhost:3000", "192.168.1.1", "en.wikipedia.org/wiki/Wolf"] {
            assert!(!web::should_ask(q), "{q}");
        }
    }

    #[test]
    fn web_predictions_are_read_from_duckduckgos_list() {
        let body = r#"["rust lang",["rust language","rust lang","rust lang book","bad\u0007char"]]"#;
        assert_eq!(web::parse(body, "rust lang"), ["rust language", "rust lang book", "badchar"]);
        assert!(web::parse("not json", "x").is_empty());
        assert!(web::parse(r#"{"error":1}"#, "x").is_empty());
    }
}
