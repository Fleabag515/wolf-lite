//! Address bar suggestions, worked out on your computer: the pages you visited or
//! bookmarked and the tabs you have open that match what you typed, ranked the way
//! Firefox ranks them ("frecency": visited often and lately ranks first), plus the
//! site address to complete inline as you type ("gi" -> "github.com/").
//!
//! It is here, not with the code that answers the address bar, so that it can be built for
//! speed: a long history is gone through at every key (see rust/Cargo.toml).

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

/// A visit in the history, a bookmark or an open tab, as much of it as matters here.
pub struct Visit<'a> {
    pub title: &'a str,
    pub url: &'a str,
    pub ts: u64,
}

pub struct Mark<'a> {
    pub title: &'a str,
    pub url: &'a str,
}

pub struct Tab<'a> {
    pub id: u64,
    pub title: &'a str,
    pub url: &'a str,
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

/// Suggestions for `q` from history (newest first), bookmarks and the open tabs but the one
/// you are on.
pub fn local<'a>(q: &str, history: &mut dyn Iterator<Item = Visit<'a>>, bookmarks: &[Mark<'a>], tabs: &[Tab], now: u64) -> Local {
    let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Local::default();
    }

    // One entry per address: its visits (the ten newest count) and whether it is bookmarked.
    let mut pages: Vec<Page> = Vec::new();
    let mut at: HashMap<&str, (usize, u32)> = HashMap::new(); // (where it is, and its visits so far)
    for h in history {
        if split_prefix(h.url).is_none_or(|(_, core)| is_local(core)) {
            continue;
        }
        let (i, n) = at.entry(h.url).or_insert_with(|| {
            pages.push(Page { url: h.url, title: h.title, frecency: 0, bookmarked: false });
            (pages.len() - 1, 0)
        });
        *n += 1;
        if *n <= 10 {
            pages[*i].frecency += visit_weight(now.saturating_sub(h.ts));
        }
    }
    for b in bookmarks {
        if split_prefix(b.url).is_none_or(|(_, core)| is_local(core)) {
            continue;
        }
        match at.get(b.url) {
            Some(&(i, _)) => {
                pages[i].frecency += 100;
                pages[i].bookmarked = true;
                if !b.title.is_empty() {
                    pages[i].title = b.title;
                }
            }
            None => {
                at.insert(b.url, (pages.len(), 0));
                pages.push(Page { url: b.url, title: b.title, frecency: 100, bookmarked: true });
            }
        }
    }

    let autofill = autofill(q, &pages);
    let mut room = Default::default();

    let tabs: Vec<Item> = tabs
        .iter()
        .filter_map(|t| {
            let (_, core) = split_prefix(t.url)?;
            (!is_local(core) && match_boost(&words, t.title, core, &mut room).is_some()).then(|| Item {
                kind: "tab",
                title: if t.title.is_empty() { t.url.to_string() } else { t.title.to_string() },
                url: t.url.to_string(),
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
