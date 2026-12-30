//! Address bar suggestions, worked out on your computer: the pages you visited or
//! bookmarked and the tabs you have open that match what you typed, ranked the way
//! Firefox ranks them ("frecency": visited often and lately ranks first), plus the
//! site address to complete inline as you type ("gi" -> "github.com/").
//!
//! Search predictions from the web come from [`web`], only when that setting is on.

use crate::{bookmarks::Bookmark, HistoryEntry, TabInfo};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Item {
    /// "tab", "bookmark" or "history".
    pub kind: &'static str,
    pub title: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<u64>,
}

/// The rest of the address to fill in after what was typed.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Autofill {
    /// What the address bar shows: what was typed, then the completion (selected).
    pub text: String,
    /// The address Enter opens.
    pub url: String,
}

#[derive(Debug, Default, PartialEq, serde::Serialize)]
pub struct Local {
    pub autofill: Option<Autofill>,
    /// Open tabs that match, to switch to.
    pub tabs: Vec<Item>,
    /// Matching history and bookmarks, best first.
    pub pages: Vec<Item>,
}

const DAY: u64 = 86_400;

/// Firefox's visit weights: a visit counts for less the older it is.
fn visit_weight(age: u64) -> u64 {
    match age / DAY {
        0..=4 => 100,
        5..=14 => 70,
        15..=31 => 50,
        32..=90 => 30,
        _ => 10,
    }
}

/// "https://www.github.com/x" -> ("https://www.", "github.com/x"). The first part is
/// what is left out when matching what you type.
fn split_prefix(url: &str) -> Option<(&str, &str)> {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    let scheme = if lower.starts_with("https://") {
        8
    } else if lower.starts_with("http://") {
        7
    } else {
        return None;
    };
    let rest = &url[scheme..];
    let www = if rest.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("www.")) { 4 } else { 0 };
    Some(url.split_at(scheme + www))
}

fn host_of(core: &str) -> &str {
    core.split(['/', '?', '#']).next().unwrap_or(core)
}

/// WolfLite's own pages and other local addresses are never suggested.
fn is_local(core: &str) -> bool {
    let host = host_of(core).rsplit('@').next().unwrap_or("");
    let host = host.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map(|(h, _)| h).unwrap_or(host);
    matches!(host.to_ascii_lowercase().as_str(), "127.0.0.1" | "localhost" | "[::1]" | "")
}

struct Page<'a> {
    url: &'a str,
    title: &'a str,
    frecency: u64,
    bookmarked: bool,
}

/// `s` in small letters, in `out`, which is used again for the next one: a long history is
/// gone through at every key.
fn lowercase<'a>(s: &str, out: &'a mut String) -> &'a str {
    out.clear();
    if s.is_ascii() {
        out.push_str(s);
        out.make_ascii_lowercase();
    } else {
        out.push_str(&s.to_lowercase());
    }
    out
}

/// How well the typed words match a page, or None if one of them is missing.
/// A site whose name starts with the first word ranks far ahead.
fn match_boost(words: &[String], title: &str, core: &str, [a, b]: &mut [String; 2]) -> Option<u64> {
    let (title, core_l) = (lowercase(title, a), lowercase(core, b));
    let mut boost = 1;
    for (i, w) in words.iter().enumerate() {
        if !title.contains(w.as_str()) && !core_l.contains(w.as_str()) {
            return None;
        }
        if i == 0 && host_of(core_l).starts_with(w.as_str()) {
            boost = 8;
        } else if i == 0 && boost == 1 {
            let starts_word = |s: &str| s.split(|c: char| !c.is_alphanumeric()).any(|p| p.starts_with(w.as_str()));
            if starts_word(title) || starts_word(core_l) {
                boost = 2;
            }
        }
    }
    Some(boost)
}

/// Suggestions for `q` from history (newest first), bookmarks and open tabs.
pub fn local(q: &str, history: &[HistoryEntry], bookmarks: &[&Bookmark], tabs: &[TabInfo], now: u64) -> Local {
    let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Local::default();
    }

    // One entry per address: its visits (the ten newest count) and whether it is bookmarked.
    let mut pages: Vec<Page> = Vec::new();
    let mut at: HashMap<&str, (usize, u32)> = HashMap::new(); // (where it is, and its visits so far)
    for h in history {
        if split_prefix(&h.url).is_none_or(|(_, core)| is_local(core)) {
            continue;
        }
        let (i, n) = at.entry(&h.url).or_insert_with(|| {
            pages.push(Page { url: &h.url, title: &h.title, frecency: 0, bookmarked: false });
            (pages.len() - 1, 0)
        });
        *n += 1;
        if *n <= 10 {
            pages[*i].frecency += visit_weight(now.saturating_sub(h.ts));
        }
    }
    for b in bookmarks {
        if split_prefix(&b.url).is_none_or(|(_, core)| is_local(core)) {
            continue;
        }
        match at.get(b.url.as_str()) {
            Some(&(i, _)) => {
                pages[i].frecency += 100;
                pages[i].bookmarked = true;
                if !b.title.is_empty() {
                    pages[i].title = &b.title;
                }
            }
            None => {
                at.insert(&b.url, (pages.len(), 0));
                pages.push(Page { url: &b.url, title: &b.title, frecency: 100, bookmarked: true });
            }
        }
    }

    let autofill = autofill(q, &pages);
    let mut room = Default::default();

    let tabs: Vec<Item> = tabs
        .iter()
        .filter(|t| !t.active)
        .filter_map(|t| {
            let (_, core) = split_prefix(&t.url)?;
            (!is_local(core) && match_boost(&words, &t.title, core, &mut room).is_some()).then(|| Item {
                kind: "tab",
                title: if t.title.is_empty() { t.url.clone() } else { t.title.clone() },
                url: t.url.clone(),
                tab_id: Some(t.id),
            })
        })
        .take(3)
        .collect();

    let mut ranked: Vec<(u64, &Page)> = pages
        .iter()
        .filter_map(|p| {
            let (_, core) = split_prefix(p.url)?;
            let title = if p.title == p.url { "" } else { p.title };
            Some(((p.frecency + 1) * match_boost(&words, title, core, &mut room)?, p))
        })
        .filter(|(_, p)| autofill.as_ref().is_none_or(|a| a.url != p.url))
        // A page that is open in a tab is offered once, as the tab to switch to.
        .filter(|(_, p)| !tabs.iter().any(|t| t.url == p.url))
        .collect();
    ranked.sort_by_key(|a| std::cmp::Reverse(a.0));
    let pages = ranked
        .into_iter()
        .take(8)
        .map(|(_, p)| Item {
            kind: if p.bookmarked { "bookmark" } else { "history" },
            title: if p.title.is_empty() { p.url.to_string() } else { p.title.to_string() },
            url: p.url.to_string(),
            tab_id: None,
        })
        .collect();

    Local { autofill, tabs, pages }
}

/// The address to complete inline. With no "/" typed, the site whose name starts with
/// what you typed, visited most; after a "/", the visited address that continues it,
/// up to its next "/".
fn autofill(q: &str, pages: &[Page]) -> Option<Autofill> {
    // Addresses are plain ASCII here; that also keeps the byte slicing below safe.
    if q.is_empty() || !q.is_ascii() || q.contains(char::is_whitespace) || q.len() > 200 {
        return None;
    }
    // What you typed, without the scheme and "www." it may start with.
    let typed = match split_prefix(q) {
        Some((_, core)) => core,
        None if q.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("www.")) => &q[4..],
        None => q,
    };
    if typed.is_empty() {
        return None;
    }
    let lead = &q[..q.len() - typed.len()];
    let continues = |s: &str| s.len() >= typed.len() && s.as_bytes()[..typed.len()].eq_ignore_ascii_case(typed.as_bytes());

    if !typed.contains('/') {
        // Sites: the visits of all their pages add up.
        let mut sites: HashMap<String, (u64, &str)> = HashMap::new();
        for p in pages {
            let Some((prefix, core)) = split_prefix(p.url) else { continue };
            let host = host_of(core);
            if !host.is_ascii() || !continues(host) {
                continue;
            }
            let e = sites.entry(host.to_ascii_lowercase()).or_insert((0, prefix));
            e.0 += p.frecency + 1;
        }
        let (host, (_, prefix)) = sites.into_iter().max_by(|a, b| a.1 .0.cmp(&b.1 .0).then_with(|| b.0.cmp(&a.0)))?;
        return Some(Autofill { text: format!("{lead}{typed}{}/", &host[typed.len()..]), url: format!("{prefix}{host}/") });
    }

    // Addresses: the most visited one that continues what was typed.
    let (_, prefix, core) = pages
        .iter()
        .filter_map(|p| {
            let (prefix, core) = split_prefix(p.url)?;
            (core.len() > typed.len() && continues(core)).then_some((p.frecency, prefix, core))
        })
        .max_by_key(|(f, _, _)| *f)?;
    let typed_core = typed;
    let rest = &core[typed_core.len()..];
    let cut = rest.find('/').map(|i| i + 1).unwrap_or(rest.len());
    let done = &core[..typed_core.len() + cut];
    Some(Autofill { text: format!("{lead}{typed_core}{}", &rest[..cut]), url: format!("{prefix}{done}") })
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

    const NOW: u64 = 2_000_000_000;

    fn h(url: &str, title: &str, days_ago: u64) -> HistoryEntry {
        HistoryEntry { url: url.into(), title: title.into(), ts: NOW - days_ago * DAY }
    }
    fn tab(id: u64, url: &str, title: &str, active: bool) -> TabInfo {
        TabInfo { id, win: 1, url: url.into(), title: title.into(), active, split: false, asleep: false, title_url: String::new(), playing: None }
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
