//! Pop-up ads and forced redirects: which new windows a page may open, and where it may send
//! the tab by itself. What happened (the click, what it landed on, what the page did since)
//! is gathered by the shell, in wolf-shell/src/popup_guard.rs; what to do about it is said
//! here. The rule behind the rules: nothing you wanted is lost without a word. So only what
//! is on the list of ad networks, or what looks like a hijacked click, is blocked, and the
//! toolbar says so and can open it.

use crate::blocking::{host, is_network, same_site, within};

/// What the last click landed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Click {
    /// Not known: a key, a frame in a frame, or too long ago. Nothing is held against a page
    /// because of that.
    Unknown,
    /// A link to this address. `aside`: it says itself that it opens somewhere else.
    Link { to: String, aside: bool },
    /// A button, or something the page says is one (or a link).
    Button,
    /// Anything else: text, a picture, a layer over the whole page.
    Elsewhere,
}

impl Click {
    /// Did you ask for a new window at `to` by clicking this?
    fn asks_for(&self, to: &str) -> bool {
        match self {
            Click::Unknown | Click::Button => true,
            // (a link that goes nowhere, "#" or "javascript:", is a button)
            Click::Link { to: link, aside } => *aside || !is_web(link) || same_site(&host(link), &host(to)),
            Click::Elsewhere => false,
        }
    }
    pub fn is_link(&self) -> bool {
        matches!(self, Click::Link { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// A new tab or window. `clicked`: there is a click (or key) behind it. `sized`: the page
    /// asks for a small window of its own, as those for signing in are.
    Window { clicked: bool, sized: bool },
    /// The tab itself goes somewhere else. `chosen`: you typed the address, went back or
    /// forward, reloaded, or are on the way that began like that or with a link you clicked.
    Leave { chosen: bool },
}

pub struct Ask<'a> {
    pub what: What,
    /// The page in the tab, and where it wants to go.
    pub page: &'a str,
    pub to: &'a str,
    /// The switch in the settings.
    pub on: bool,
    /// You allow this site everything, or it is one of WolfLite's own pages.
    pub trusted: bool,
    pub click: &'a Click,
    /// Windows this page asked for so far with clicks on anything but a link to them.
    pub so_far: u32,
    /// The same click did the other thing too: sent the tab somewhere (for a window), or
    /// opened a window (for the tab).
    pub both: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Block,
    /// Allow it, unless the same click turns out to send the tab somewhere too.
    Wait,
}

pub fn verdict(a: &Ask) -> Verdict {
    use Verdict::*;
    if a.trusted {
        return Allow;
    }
    if let What::Window { clicked: false, .. } = a.what {
        return Block; // (with the switch off as well, as it always was)
    }
    if !a.on || !is_web(a.page) {
        return Allow;
    }
    let other_site = is_web(a.to) && !same_site(&host(a.to), &host(a.page));
    let ad = other_site && is_network(a.to);
    match a.what {
        What::Window { .. } if ad => Block,
        What::Window { sized, .. } if !sized && other_site && !a.click.asks_for(a.to) => if a.so_far > 0 || a.both { Block } else { Wait },
        What::Leave { chosen: false } if ad && (a.both || !a.click.is_link()) => Block,
        _ => Allow,
    }
}

pub fn is_web(url: &str) -> bool {
    let l = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// The site of a page, as it is put on the list of those that may open pop-ups.
pub fn site(page: &str) -> String {
    let h = host(page);
    h.strip_prefix("www.").map(str::to_string).unwrap_or(h)
}

pub fn is_on(list: &[String], page: &str) -> bool {
    let host = host(page);
    list.iter().map(|s| s.trim().trim_start_matches("www.").to_ascii_lowercase()).any(|s| !s.is_empty() && within(&host, &s))
}

/// What was blocked on the page in a tab, for the notice in the toolbar.
#[derive(Debug, Clone)]
pub struct Blocked {
    pub site: String,
    /// The last one.
    pub url: String,
    pub redirect: bool,
    pub count: u32,
    /// A number for the page, so that a notice that was put away only comes back on another.
    pub page: u64,
    /// The page is gone already: this is told on the one it went on to.
    pub past: bool,
}

impl Blocked {
    pub fn told(&self) -> serde_json::Value {
        let web = is_web(&self.url);
        serde_json::json!({
            "site": self.site, "from": if web { host(&self.url) } else { self.site.clone() },
            "redirect": self.redirect, "count": self.count, "page": self.page, "opens": web,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://films.example/watch";
    const AD: &str = "https://ad.doubleclick.net/x";
    const OTHER: &str = "https://casino.test/win";

    fn ask<'a>(what: What, to: &'a str, click: &'a Click) -> Ask<'a> {
        Ask { what, page: PAGE, to, on: true, trusted: false, click, so_far: 0, both: false }
    }
    const TAB: What = What::Window { clicked: true, sized: false };
    const SMALL: What = What::Window { clicked: true, sized: true };
    const UNASKED: What = What::Window { clicked: false, sized: false };
    const FORCED: What = What::Leave { chosen: false };
    fn link(to: &str, aside: bool) -> Click {
        Click::Link { to: to.into(), aside }
    }

    #[test]
    fn a_window_nobody_clicked_for_is_blocked() {
        for (on, trusted, want) in [(true, false, Verdict::Block), (false, false, Verdict::Block), (true, true, Verdict::Allow)] {
            assert_eq!(verdict(&Ask { on, trusted, ..ask(UNASKED, OTHER, &Click::Unknown) }), want);
        }
    }

    #[test]
    fn a_window_of_an_ad_network_is_blocked_whatever_was_clicked() {
        for click in [Click::Elsewhere, Click::Button, Click::Unknown, link(AD, true)] {
            assert_eq!(verdict(&ask(TAB, AD, &click)), Verdict::Block, "{click:?}");
            assert_eq!(verdict(&ask(SMALL, AD, &click)), Verdict::Block, "{click:?}");
        }
        // ... but not on its own site, nor where you allow it, nor with the switch off
        assert_eq!(verdict(&Ask { page: "https://www.hotjar.com/", ..ask(TAB, "https://insights.hotjar.com/", &Click::Elsewhere) }), Verdict::Allow);
        assert_eq!(verdict(&Ask { trusted: true, ..ask(TAB, AD, &Click::Elsewhere) }), Verdict::Allow);
        assert_eq!(verdict(&Ask { on: false, ..ask(TAB, AD, &Click::Elsewhere) }), Verdict::Allow);
    }

    #[test]
    fn a_hijacked_click_opens_nothing_the_second_time_or_if_the_tab_goes_too() {
        let next = link("https://films.example/next", false);
        for click in [&Click::Elsewhere, &next] {
            assert_eq!(verdict(&ask(TAB, OTHER, click)), Verdict::Wait);
            assert_eq!(verdict(&Ask { so_far: 1, ..ask(TAB, OTHER, click) }), Verdict::Block);
            assert_eq!(verdict(&Ask { both: true, ..ask(TAB, OTHER, click) }), Verdict::Block);
            assert_eq!(verdict(&Ask { so_far: 1, on: false, ..ask(TAB, OTHER, click) }), Verdict::Allow);
        }
    }

    #[test]
    fn windows_you_asked_for_always_open() {
        let often = |a: Ask| verdict(&Ask { so_far: 9, both: true, ..a });
        assert_eq!(often(ask(TAB, "https://help.films.example/", &Click::Elsewhere)), Verdict::Allow, "the same site");
        assert_eq!(often(ask(TAB, OTHER, &link("https://www.casino.test/", false))), Verdict::Allow, "a link there");
        assert_eq!(often(ask(TAB, OTHER, &link("https://films.example/out?1", true))), Verdict::Allow, "target=_blank, by way of the site itself");
        assert_eq!(often(ask(TAB, OTHER, &link("javascript:void(0)", false))), Verdict::Allow, "a link that is a button");
        assert_eq!(often(ask(TAB, OTHER, &Click::Button)), Verdict::Allow);
        assert_eq!(often(ask(TAB, OTHER, &Click::Unknown)), Verdict::Allow);
        assert_eq!(often(ask(TAB, "about:blank", &Click::Elsewhere)), Verdict::Allow);
        assert_eq!(often(ask(SMALL, "https://accounts.google.com/o/oauth2/auth", &Click::Elsewhere)), Verdict::Allow, "signing in");
    }

    #[test]
    fn a_page_may_send_the_tab_anywhere_but_to_an_ad() {
        for to in ["https://checkout.stripe.com/pay", "https://bit.ly/x", "https://accounts.google.com/", OTHER, "https://films.example/2"] {
            assert_eq!(verdict(&Ask { both: true, ..ask(FORCED, to, &Click::Elsewhere) }), Verdict::Allow, "{to}");
        }
        for click in [Click::Unknown, Click::Elsewhere, Click::Button] {
            assert_eq!(verdict(&ask(FORCED, AD, &click)), Verdict::Block, "{click:?}");
        }
        assert_eq!(verdict(&Ask { on: false, ..ask(FORCED, AD, &Click::Unknown) }), Verdict::Allow);
        assert_eq!(verdict(&Ask { trusted: true, ..ask(FORCED, AD, &Click::Unknown) }), Verdict::Allow);
    }

    #[test]
    fn you_may_go_anywhere_but_not_as_one_of_two_things_a_click_does() {
        let chosen = What::Leave { chosen: true };
        assert_eq!(verdict(&ask(chosen, AD, &Click::Unknown)), Verdict::Allow, "typed");
        assert_eq!(verdict(&ask(FORCED, AD, &link(AD, false))), Verdict::Allow, "a link to it");
        assert_eq!(verdict(&Ask { both: true, ..ask(FORCED, AD, &link("https://films.example/next", true)) }), Verdict::Block, "the pop-under");
        assert_eq!(verdict(&Ask { page: "about:blank", ..ask(FORCED, AD, &Click::Unknown) }), Verdict::Allow, "a new tab");
    }

    #[test]
    fn sites_that_are_allowed_count_with_everything_under_them() {
        let list = ["www.Films.example".to_string(), " ".into()];
        assert!(is_on(&list, "https://films.example/a") && is_on(&list, "http://m.films.example:8080/"));
        assert!(!is_on(&list, "https://films.example.evil.test/") && !is_on(&list, "https://notfilms.example/"));
        assert_eq!(site("https://www.films.example/a?b"), "films.example");
        assert!(is_web("HTTPS://a.test") && is_web("http://a") && !is_web("about:blank") && !is_web("chrome-extension://x/"));
    }
}
