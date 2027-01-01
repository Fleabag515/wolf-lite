//! Match patterns ("https://*.example.com/*"): which addresses an add-on may have to do with.

/// Websites only: whatever an add-on asks for, it gets nothing else (not WolfLite's own pages,
/// not files).
pub fn known(p: &str) -> Option<Vec<String>> {
    if p == "<all_urls>" {
        return Some(vec!["http://*/*".into(), "https://*/*".into()]);
    }
    let (scheme, rest) = p.split_once("://")?;
    let (host, path) = rest.split_once('/')?;
    let fine = host == "*" || { let h = host.strip_prefix("*.").unwrap_or(host); !h.is_empty() && !h.contains('*') };
    let schemes: &[&str] = match scheme {
        "*" => &["http", "https"],
        "http" | "https" => &[scheme],
        _ => return None,
    };
    fine.then(|| schemes.iter().map(|s| format!("{s}://{host}/{path}")).collect())
}

/// All that are known of these, in the form the engine takes them in.
pub fn all<'a>(list: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = list.into_iter().filter_map(known).flatten().collect();
    out.sort();
    out.dedup();
    out
}

/// Does `*` in `p` stand for something so that it is `text`?
pub fn glob(p: &str, text: &str) -> bool {
    let (mut parts, mut rest) = (p.split('*'), text);
    let Some(r) = parts.next().and_then(|first| rest.strip_prefix(first)) else { return false };
    rest = r;
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else { return rest.is_empty() };
    for m in middle {
        let Some(i) = rest.find(m) else { return false };
        rest = &rest[i + m.len()..];
    }
    rest.ends_with(last)
}

/// Is this address one of them? (Of [`all`]. The port doesn't matter, as in Firefox.)
pub fn fits(patterns: &[String], url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    let (Some(host), true) = (u.host_str(), matches!(u.scheme(), "http" | "https")) else { return false };
    let path = format!("{}{}", u.path(), u.query().map(|q| format!("?{q}")).unwrap_or_default());
    patterns.iter().any(|p| {
        let Some((scheme, rest)) = p.split_once("://") else { return false };
        let Some((h, want)) = rest.split_once('/') else { return false };
        let there = h == "*" || h.strip_prefix("*.").is_some_and(|d| host == d || host.ends_with(&format!(".{d}"))) || h == host;
        scheme == u.scheme() && there && glob(&format!("/{want}"), &path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_add_on_gets_the_websites_it_asked_for_and_nothing_else() {
        let p = |l: &[&str]| all(l.iter().copied());
        let every = p(&["<all_urls>", "file:///*", "wolf://localhost/*", "moz-extension://*/*", "about:blank"]);
        assert_eq!(every, ["http://*/*", "https://*/*"]);
        assert!(fits(&every, "https://a.test/x?y") && fits(&every, "http://localhost:8080/"));
        for no in ["wolf://localhost/settings", "file:///etc/passwd", "about:blank", "moz-extension://a/b", "", "data:text/html,x"] {
            assert!(!fits(&every, no), "{no}");
        }
        let some = p(&["https://*.proton.me/*", "*://one.test/a/*"]);
        for yes in ["https://proton.me/", "https://account.proton.me/x", "http://one.test/a/b", "https://one.test:8443/a/?q"] {
            assert!(fits(&some, yes), "{yes}");
        }
        for no in ["http://proton.me/", "https://notproton.me/", "https://proton.me.evil.test/", "https://one.test/b", "https://x@evil.test/https://proton.me/"] {
            assert!(!fits(&some, no), "{no}");
        }
    }

    #[test]
    fn stars_stand_for_anything() {
        for (p, t, is) in [("assets/*.png", "assets/a/b.png", true), ("assets/*.png", "assets/b.pngx", false), ("a", "a", true), ("a", "ab", false), ("*", "", true), ("a*b*c", "a-b-b-c", true), ("ab*b", "ab", false)] {
            assert_eq!(glob(p, t), is, "{p} {t}");
        }
    }
}
