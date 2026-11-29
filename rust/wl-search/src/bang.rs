//! Site-search keywords (local "!bang"-style shortcuts).
//!
//! Our own keyword set pointing at user-configurable engines — no middleman
//! service, works with DuckDuckGo/Startpage/SearXNG out of the box.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bang {
    /// Trigger word after "!", e.g. "ddg".
    pub keyword: &'static str,
    pub name: &'static str,
    /// URL template containing %s replaced by the URL-encoded query.
    pub url_template: &'static str,
}

pub const BANGS: &[Bang] = &[
    Bang {
        keyword: "d",
        name: "DuckDuckGo",
        url_template: "https://duckduckgo.com/?q=%s",
    },
    Bang {
        keyword: "s",
        name: "Startpage",
        url_template: "https://www.startpage.com/sp/search?query=%s",
    },
    Bang {
        keyword: "w",
        name: "Wikipedia",
        url_template: "https://en.wikipedia.org/wiki/Special:Search?search=%s",
    },
    Bang {
        keyword: "yt",
        name: "YouTube",
        url_template: "https://www.youtube.com/results?search_query=%s",
    },
    Bang {
        keyword: "gh",
        name: "GitHub",
        url_template: "https://github.com/search?q=%s",
    },
    Bang {
        keyword: "searx",
        name: "SearXNG (searx.be)",
        url_template: "https://searx.be/search?q=%s",
    },
];

/// Resolve a "!keyword rest of query" string. Returns the bang and the
/// navigation URL with the rest encoded, or None when the query isn't a bang.
pub fn resolve_bang(query: &str) -> Option<(&'static Bang, String)> {
    let query = query.trim();
    let rest = query.strip_prefix('!')?;
    let (keyword, tail) = match rest.split_once(char::is_whitespace) {
        Some((kw, tail)) => (kw, tail.trim()),
        None => (rest, ""),
    };
    let bang = BANGS.iter().find(|b| b.keyword == keyword)?;
    let encoded: String = tail
        .bytes()
        .flat_map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                vec![b as char]
            }
            _ => format!("%{b:02X}").chars().collect(),
        })
        .collect();
    Some((bang, bang.url_template.replace("%s", &encoded)))
}
