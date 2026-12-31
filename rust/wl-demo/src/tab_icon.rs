//! The icon a tab shows: the one its page declares, or /favicon.ico of its site.
//!
//! What a page declares is not to be trusted. The toolbar loads the picture, and the toolbar
//! may do what no page may, so only addresses that the page could be expected to use get that
//! far ([`icon_address`]), and only so many of them ([`TabIcon::set`]). A picture that holds up the
//! toolbar isn't loaded again soon ([`Watch`]).

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The longest addresses accepted, in bytes. (icon.js knows them too, and the kinds of pictures.)
pub const PICTURE_MAX: usize = 100 * 1024;
const ADDRESS_MAX: usize = 2048;

/// A page can change its icon this many times in a row, and then once in so many seconds.
const CHANGES: f32 = 10.0;
const SECONDS_EACH: f32 = 5.0;

/// scheme://host[:port] of a web page, written as a browser does (`new URL(url).origin`).
/// `url` comes from the web engine. None for anything that isn't a website.
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://").filter(|(s, _)| matches!(*s, "http" | "https"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    let host = host.strip_suffix(if scheme == "http" { ":80" } else { ":443" }).unwrap_or(&host);
    (!host.is_empty()).then(|| format!("{scheme}://{host}"))
}

/// Where a host is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// This computer.
    Here,
    /// The network it is in: the router, a printer.
    Near,
    Internet,
}

fn place_v4(ip: Ipv4Addr) -> Place {
    match ip.octets() {
        [0 | 127, ..] => Place::Here,
        [100, 64..=127, ..] => Place::Near,
        _ if ip.is_private() || ip.is_link_local() => Place::Near,
        _ => Place::Internet,
    }
}

/// Of a host name or address as a browser writes it; None if it isn't one.
fn place(host: &str) -> Option<Place> {
    if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        let ip: Ipv6Addr = ip.parse().ok()?;
        // (the forms with an IPv4 address at their end; ::1 and :: count as 0.0.0.x)
        let v4 = match ip.segments() {
            [0, 0, 0, 0, 0, 0 | 0xffff, a, b] | [0x64, 0xff9b, 0, 0, 0, 0, a, b] => Some(Ipv4Addr::from((a as u32) << 16 | b as u32)),
            _ => None,
        };
        return Some(match (v4, ip.segments()[0]) {
            (Some(ip), _) => place_v4(ip),
            (_, 0xfc00..=0xfdff | 0xfe80..=0xfebf) => Place::Near,
            _ => Place::Internet,
        });
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.split('.').any(|l| l.is_empty() || !l.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))) {
        return None;
    }
    let last = host.rsplit('.').next()?;
    if last.bytes().all(|b| b.is_ascii_digit()) || last.starts_with("0x") {
        return host.parse().ok().map(place_v4); // (not 2130706433 or 127.1, which are addresses too)
    }
    let under = |names: &[&str]| names.iter().any(|n| crate::blocking::within(host, n));
    Some(if under(&["localhost"]) {
        Place::Here
    } else if under(&["local", "internal", "home.arpa"]) || !host.contains('.') {
        Place::Near
    } else {
        Place::Internet
    })
}

/// "host" or "host:8080".
fn host_of(authority: &str) -> Option<&str> {
    let ends = authority.rfind(']').map_or(0, |i| i + 1);
    let Some(colon) = authority[ends..].find(':') else { return Some(authority) };
    let (host, port) = authority.split_at(ends + colon);
    let port = &port[1..];
    let ok = port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p != 0);
    ok.then_some(host)
}

/// `icon`, if the page at `page` may have it as its icon. (Browsers give a link's address in
/// one form only, so any other is refused.) `tor`: in a window that goes through Tor.
pub fn icon_address<'a>(page: &str, icon: &'a str, tor: bool) -> Option<&'a str> {
    let data = icon.starts_with("data:");
    if !icon.bytes().all(|b| matches!(b, 0x21..=0x7e) || data && b == b' ') {
        return None;
    }
    let from = origin_of(page)?;
    if data {
        const KINDS: [&str; 6] = ["png", "jpeg", "gif", "webp", "x-icon", "svg+xml"];
        const IMAGE: &str = "data:image/";
        let kind = icon.get(IMAGE.len()..).filter(|_| icon[..IMAGE.len()].eq_ignore_ascii_case(IMAGE))?;
        let kind = &kind[..kind.find([';', ','])?];
        let ok = icon.len() <= PICTURE_MAX && icon.contains(',') && KINDS.iter().any(|k| kind.eq_ignore_ascii_case(k));
        return ok.then_some(icon);
    }
    let encrypted = icon.starts_with("https://");
    let rest = icon.strip_prefix(if encrypted { "https://" } else { "http://" })?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if icon.len() > ADDRESS_MAX || icon.contains('\\') || authority.contains('@') || !encrypted && from.starts_with("https:") {
        return None;
    }
    let host = host_of(authority)?;
    let ok = match place(host)? {
        // (WolfLite itself may have a port there, and other programs do)
        Place::Here => origin_of(icon)? == from,
        // A website has no business with your router. One that is near itself may have.
        Place::Near => {
            let page_host = from.split_once("://").and_then(|(_, a)| host_of(a))?;
            place(page_host).is_some_and(|p| p != Place::Internet)
        }
        Place::Internet => true,
    };
    // (whoever runs the last computer on the way through Tor could read and change it)
    let secret = !tor || encrypted || host.strip_suffix('.').unwrap_or(host).ends_with(".onion");
    (ok && secret).then_some(icon)
}

/// Those of `icons`, one a line, the best first, that the page at `page` may have and that are
/// `fine`, in the same form. (Two: if one isn't there, the next best may be.)
pub fn icon_addresses(page: &str, icons: &str, tor: bool, fine: impl Fn(&str) -> bool) -> Option<String> {
    let all: Vec<&str> = icons.split('\n').take(2).filter_map(|i| icon_address(page, i, tor)).filter(|i| fine(i)).collect();
    (!all.is_empty()).then(|| all.join("\n"))
}

/// How long after it was given a site's icon the toolbar may have been lost because of that:
/// a small picture can take minutes to draw.
const SUSPECT: Duration = Duration::from_secs(120);
/// So long there are no icons for the sites that may have been the reason. (One of them was, at
/// most. The others get theirs back.)
const BARRED: Duration = Duration::from_secs(10 * 60);
/// If it is lost again within the first time, a site may be hiding behind ever new names: then
/// no website has an icon for the second.
const AGAIN: Duration = Duration::from_secs(2 * 60 * 60);
const NONE_AT_ALL: Duration = Duration::from_secs(60 * 60);

/// Keeps icons from making the toolbar unusable again and again.
#[derive(Default)]
pub struct Watch {
    /// The sites whose icons the toolbar was given lately.
    given: Vec<(Instant, String)>,
    /// The sites that have none, and until when; and until when none has one.
    barred: Vec<(Instant, String)>,
    all_barred: Option<Instant>,
    lost: Option<Instant>,
}

impl Watch {
    /// The toolbar wants the icon of this site. Some: not before so long.
    pub fn ask(&mut self, site: &str, now: Instant) -> Option<Duration> {
        self.barred.retain(|(until, _)| *until > now);
        let until = self.barred.iter().filter(|(_, s)| s == site).map(|(until, _)| *until).chain(self.all_barred).max();
        let wait = until.map(|u| u.saturating_duration_since(now)).filter(|w| !w.is_zero());
        if wait.is_none() {
            self.given.retain(|(t, s)| s != site && now.saturating_duration_since(*t) < SUSPECT);
            self.given.push((now, site.to_string()));
        }
        wait
    }

    /// The toolbar hung or crashed. If an icon was the reason, the next one would go the same way.
    pub fn toolbar_lost(&mut self, now: Instant) {
        let suspects: Vec<_> = std::mem::take(&mut self.given).into_iter().filter(|(t, _)| now.saturating_duration_since(*t) < SUSPECT).collect();
        if suspects.is_empty() {
            return;
        }
        if self.lost.replace(now).is_some_and(|t| now.saturating_duration_since(t) < AGAIN) {
            self.all_barred = Some(now + NONE_AT_ALL);
        }
        self.barred.extend(suspects.into_iter().map(|(_, s)| (now + BARRED, s)));
    }
}

/// The icon of the site in a tab. It goes with the site: for any other, there is none.
#[derive(Clone, Debug, Default)]
pub struct TabIcon {
    /// As [`origin_of`] says.
    site: String,
    /// What the page declares, if that may be used, as [`icon_addresses`] says. (The tabs are
    /// copied all the time, and this can be long.)
    address: Option<Arc<str>>,
    /// Another number for each change.
    mark: u64,
    /// How many changes are left, as of when.
    left: Option<(f32, Instant)>,
    /// What the page has said since there were none left.
    waiting: Option<Option<Arc<str>>>,
}

fn next_mark() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Relaxed) + 1
}

impl TabIcon {
    /// The page there says what its icon is (None: nothing that may be used). Is that new?
    pub fn set(&mut self, site: String, address: Option<&str>, now: Instant) -> bool {
        let same = self.site == site;
        if same && self.mark != 0 && self.address.as_deref() == address {
            self.waiting = None;
            return false;
        }
        let left = self.left.filter(|_| same).map_or(CHANGES, |(n, t)| (n + now.saturating_duration_since(t).as_secs_f32() / SECONDS_EACH).min(CHANGES));
        if left < 1.0 {
            self.waiting = Some(address.map(Into::into));
            return false;
        }
        *self = TabIcon { site, address: address.map(Into::into), mark: next_mark(), left: Some((left - 1.0, now)), waiting: None };
        true
    }

    /// Takes the last one that came too soon, if it no longer does. (The page won't say it again.)
    pub fn catch_up(&mut self, now: Instant) {
        if let Some(address) = self.waiting.take() {
            self.set(self.site.clone(), address.as_deref(), now);
        }
    }

    /// For a tab that comes back, with what was written down for it (which can be anything).
    pub fn remembered(url: &str, icon: &str) -> Self {
        let Some(site) = origin_of(url) else { return Self::default() };
        let address = icon_addresses(url, icon, crate::tor::port().is_some(), |_| true).map(Into::into);
        TabIcon { site, address, mark: next_mark(), left: None, waiting: None }
    }

    /// The number of the icon for the page at `url`. None: nothing is known yet.
    pub fn mark_at(&self, url: &str) -> Option<u64> {
        (self.mark != 0 && origin_of(url).as_ref() == Some(&self.site)).then_some(self.mark)
    }

    /// What to write down for the page at `url`: addresses, never a whole picture.
    pub fn to_remember(&self, url: &str) -> String {
        let all = self.address.as_deref().filter(|_| self.mark_at(url).is_some()).unwrap_or_default();
        all.split('\n').filter(|a| a.starts_with("http")).collect::<Vec<_>>().join("\n")
    }

    /// The addresses to try for the page of `site`, the best first.
    pub fn candidates(&self, site: &str, tor: bool) -> Vec<String> {
        let mut all: Vec<String> = self.address.iter().filter(|_| self.site == site).flat_map(|a| a.split('\n')).map(Into::into).collect();
        let usual = format!("{site}/favicon.ico");
        if icon_address(site, &usual, tor).is_some() && !all.contains(&usual) {
            all.push(usual);
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn an_origin_is_what_the_browser_says() {
        for (url, origin) in [
            ("https://a.test/x?y#z", "https://a.test"),
            ("https://a.test", "https://a.test"),
            ("https://a.test?x", "https://a.test"),
            ("http://A.Test:80/", "http://a.test"),
            ("https://a.test:443/", "https://a.test"),
            ("https://a.test:80/", "https://a.test:80"),
            ("http://a.test:8080/", "http://a.test:8080"),
            ("https://user:pw@a.test/", "https://a.test"),
            ("https://a.test@evil.test/", "https://evil.test"),
            ("https://a.test/@evil.test/", "https://a.test"),
            ("http://[::1]:80/", "http://[::1]"),
        ] {
            assert_eq!(origin_of(url).as_deref(), Some(origin), "{url}");
        }
        for no in ["", "about:blank", "wolf://localhost/start", "file:///etc/passwd", "https:///x", "https://", "data:image/png,x", "HTTP://a.test/", "javascript:http://a.test/"] {
            assert_eq!(origin_of(no), None, "{no}");
        }
    }

    fn may(page: &str, icon: &str) -> bool {
        icon_address(page, icon, false) == Some(icon)
    }
    const SITE: &str = "https://site.test/a/b?c";
    const PLAIN: &str = "http://site.test/";

    #[test]
    fn a_page_can_have_an_icon_of_its_own_or_from_elsewhere() {
        for icon in ["https://site.test/i.png", "https://cdn.example/i.svg?v=2#x", "https://cdn.example:8443/i", "https://[2001:db8::1]/i.png", "https://8.8.8.8/i", "https://cdn.example./i", "https://a_b.example/i"] {
            assert!(may(SITE, icon) && may(PLAIN, icon), "{icon}");
        }
        assert!(may(PLAIN, "http://cdn.example/i.png"));
        for kind in ["png", "jpeg", "gif", "webp", "x-icon", "svg+xml"] {
            assert!(may(SITE, &format!("data:image/{kind};base64,AAAA")) && may(SITE, &format!("data:IMAGE/{kind},AAAA")), "{kind}");
        }
        assert!(may(SITE, "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg'></svg>"));
        let long = |start: &str, n: usize| start.to_string() + &"x".repeat(n - start.len());
        let data = |n| long("data:image/png,", n);
        assert!(may(SITE, &data(102_400)) && !may(SITE, &data(102_401)));
        let web = |n| long("https://site.test/", n);
        assert!(may(SITE, &web(2048)) && !may(SITE, &web(2049)));
    }

    #[test]
    fn anything_else_is_refused() {
        for icon in [
            "", "http://site.test/i.png", "javascript:alert(1)", "file:///etc/passwd", "blob:https://site.test/1-2", "wolf://localhost/start", "about:blank", "chrome-extension://abc/i.png",
            "//site.test/i.png", "/i.png", "i.png", "ftp://site.test/i", "HTTPS://site.test/i.png", "https://Site.test/i.png", "https:/site.test/i", "https://", "https:///i",
            "https://site.test/a b", "https://site.test/a\nb", "https://site.test/\0", "https://site.test/\u{e9}", "https://s\u{ef}te.test/", "https://site.test/x\" onload=\"y", " https://site.test/", "https://site.test\\@evil.test/", "https://site.test/\\",
            "https://user@site.test/", "https://user:pw@site.test/", "https://site.test:0/", "https://site.test:99999/", "https://site.test:x/", "https://site.test:/", "https://site.test:+80/",
            "https://a..b/", "https://.a.test/", "https://a.test../", "https://a%2eb/", "https://[::1/", "https://[x]/", "https://[::1]x/", "https://1.2.3/", "https://1.2.3.4.5/", "https://256.1.1.1/",
            "data:text/html,<script>", "data:image/svg+xmlx,", "data:image/png", "data:image/png;base64", "data:image/,x", "data:image/avif,x", "data:,x", "data:image/png,a\nb", "data:image/png,\u{e9}", "data:",
        ] {
            assert!(!may(SITE, icon), "{icon:?}");
        }
        for page in ["", "about:blank", "wolf://localhost/start", "file:///x.html", "data:text/html,x"] {
            assert!(!may(page, "https://site.test/i.png") && !may(page, "data:image/png,x"), "{page}");
        }
    }

    /// (By its address. Where that redirects to is up to the web engine: see `loadPicture` in chrome.html.)
    #[test]
    fn a_website_can_not_have_the_toolbar_ask_this_computer_or_the_network_it_is_in() {
        const HERE: [&str; 17] = [
            "127.0.0.1", "127.0.0.1:8090", "127.8.9.1", "127.1", "2130706433", "0x7f000001", "0.0.0.0", "localhost", "a.localhost", "localhost.", "127.0.0.1.", "[::1]", "[::]", "[::ffff:127.0.0.1]", "[::ffff:7f00:1]", "[::7f00:1]", "[64:ff9b::7f00:1]",
        ];
        const NEAR: [&str; 18] = [
            "192.168.1.1", "10.0.0.1", "172.16.0.1", "172.31.255.1", "169.254.1.1", "100.64.0.1", "[fe80::1]", "[febf::1]", "[fc00::1]", "[fd12::1]", "[::ffff:192.168.1.1]", "[::ffff:a00:1]", "[::c0a8:101]", "[64:ff9b::a00:1]", "router", "nas.local", "x.internal", "x.home.arpa",
        ];
        for host in HERE.into_iter().chain(NEAR) {
            for page in [SITE, PLAIN, "https://8.8.8.8/"] {
                assert!(!may(page, &format!("https://{host}/i.png")) && !may(page, &format!("http://{host}/i.png")), "{host}");
            }
        }
        // Next to these there are ordinary ones.
        for host in ["172.32.0.1", "100.128.0.1", "[2001::1]", "[64:ff9b::808:808]", "[::ffff:808:808]", "notlocalhost.test", "local.test", "localhost.test"] {
            assert!(may(SITE, &format!("https://{host}/i.png")), "{host}");
        }
        // A page there can have its own ...
        assert!(may("http://127.0.0.1:3000/a", "http://127.0.0.1:3000/i.png") && may("http://localhost/", "http://localhost/i.png") && may("http://127.0.0.1:3000/", "https://cdn.example/i.png"));
        // ... and not that of another program, WolfLite for one.
        for other in ["http://127.0.0.1:8090/i.png", "http://127.0.0.1/i.png", "http://localhost:3000/i.png", "https://127.0.0.1:3000/i.png"] {
            assert!(!may("http://127.0.0.1:3000/", other), "{other}");
        }
        assert!(may("http://192.168.1.5/", "http://192.168.1.6/i.png") && may("http://router/", "http://10.0.0.1/i.png") && may("http://127.0.0.1:3000/", "http://nas.local/i.png"));
        assert!(!may("http://192.168.1.5/", "http://127.0.0.1/i.png"));
    }

    #[test]
    fn behind_tor_only_what_is_encrypted_is_asked_for() {
        let may = |page: &str, icon: &str| icon_address(page, icon, true).is_some();
        assert!(may("http://a.onion/", "http://b.onion/i.png") && may("http://a.onion/", "https://b.test/i.png") && may(PLAIN, "data:image/png,x"));
        for no in ["http://b.test/i.png", "http://a.onion.test/", "http://onion/", "http://127.0.0.1/", "http://192.168.1.1/"] {
            assert!(!may("http://a.onion/", no), "{no}");
        }
        assert_eq!(TabIcon::default().candidates("http://a.onion", true), ["http://a.onion/favicon.ico"]);
        assert!(TabIcon::default().candidates("http://a.test", true).is_empty());
    }

    #[test]
    fn a_page_can_change_its_icon_only_so_often() {
        let (mut i, t) = (TabIcon::default(), Instant::now());
        let site = || "https://a.test".to_string();
        let icon = |n: i32| format!("https://a.test/{n}.png");
        assert_eq!((0..100).filter(|n| i.set(site(), Some(&icon(*n)), t)).count(), 10);
        assert_eq!(i.mark_at("https://a.test/x").is_some(), i.address.as_deref() == Some(&icon(9)));
        let before = i.mark;
        assert!(!i.set(site(), Some(&icon(9)), t), "the same one costs nothing");
        assert!(!i.set(site(), Some(&icon(20)), t + Duration::from_secs(4)));
        assert_eq!(i.mark, before);
        assert!(i.set(site(), Some(&icon(21)), t + Duration::from_millis(5100)));
        assert!(!i.set(site(), None, t + Duration::from_millis(5200)) && i.mark > before);
        // The last one that came too soon is there later, unless the page took it back.
        let shown = |i: &TabIcon| i.candidates("https://a.test", false)[0].clone();
        assert!(!i.set(site(), Some(&icon(30)), t + Duration::from_millis(5300)) && !i.set(site(), Some(&icon(31)), t + Duration::from_millis(5400)));
        i.catch_up(t + Duration::from_millis(9000));
        assert_eq!(shown(&i), icon(21));
        i.catch_up(t + Duration::from_millis(10300));
        assert_eq!(shown(&i), icon(31));
        let mark = i.mark;
        assert!(!i.set(site(), Some(&icon(32)), t + Duration::from_millis(10400)) && !i.set(site(), Some(&icon(31)), t + Duration::from_millis(10500)));
        i.catch_up(t + Duration::from_secs(60));
        assert_eq!((shown(&i), i.mark), (icon(31), mark));
        // Another site has all of its own.
        assert!((0..10).all(|n| i.set("https://b.test".into(), Some(&icon(n)), t)));
        // That there is none is news too, the first time.
        let mut none = TabIcon::default();
        assert!(none.mark_at("https://a.test/").is_none() && none.set(site(), None, t) && !none.set(site(), None, t));
    }

    #[test]
    fn a_page_can_have_a_next_best_icon() {
        let good = |icons: &str| icon_addresses(SITE, icons, false, |i| !i.contains("ads"));
        assert_eq!(good("https://a.test/1\nhttps://a.test/2\nhttps://a.test/3").as_deref(), Some("https://a.test/1\nhttps://a.test/2"));
        assert_eq!(good("javascript:x\nhttps://a.test/2").as_deref(), Some("https://a.test/2"));
        assert_eq!(good("https://ads.test/1\nhttps://a.test/2").as_deref(), Some("https://a.test/2"));
        assert_eq!((good(""), good("\n"), good("x\nhttps://127.0.0.1/")), (None, None, None));
        let mut i = TabIcon::default();
        i.set("https://a.test".into(), Some("https://a.test/1\nhttps://a.test/favicon.ico"), Instant::now());
        assert_eq!(i.candidates("https://a.test", false), ["https://a.test/1", "https://a.test/favicon.ico"], "none of them twice");
        i.set("https://a.test".into(), Some("data:image/png,x\nhttps://a.test/2"), Instant::now());
        assert_eq!(i.to_remember("https://a.test/"), "https://a.test/2");
        assert_eq!(TabIcon::remembered("https://a.test/", "https://a.test/1\nfile:///x").candidates("https://a.test", false), ["https://a.test/1", "https://a.test/favicon.ico"]);
    }

    #[test]
    fn an_icon_that_costs_the_toolbar_is_not_loaded_again_soon() {
        let (mut w, t) = (Watch::default(), Instant::now());
        let after = |s: u64| t + Duration::from_secs(s);
        w.toolbar_lost(t);
        assert!(w.lost.is_none(), "no icon was the reason");
        assert!(w.ask("https://long-ago.test", t).is_none() && w.ask("https://bad.test", after(100)).is_none() && w.ask("https://calm.test", after(101)).is_none());
        w.toolbar_lost(after(130));
        assert_eq!(w.ask("https://bad.test", after(131)), Some(Duration::from_secs(599)));
        assert!(w.ask("https://long-ago.test", after(131)).is_none() && w.ask("https://calm.test", after(131)).is_some());
        // One that had nothing to do with it gets its icon back.
        assert!(w.ask("https://calm.test", after(731)).is_none());
        // Lost again: under a new name, perhaps. Now there are none for an hour ...
        assert!(w.ask("https://h2.bad.test", after(740)).is_none());
        w.toolbar_lost(after(750));
        assert_eq!(w.ask("https://h3.bad.test", after(750)), Some(Duration::from_secs(3600)));
        w.toolbar_lost(after(760));
        assert_eq!(w.ask("https://h3.bad.test", after(760)), Some(Duration::from_secs(3590)), "that was no icon");
        assert!(w.ask("https://h3.bad.test", after(4351)).is_none());
        // ... and each further time costs another hour, at once.
        w.toolbar_lost(after(4360));
        assert!(w.ask("https://calm.test", after(4361)).is_some());
    }

    #[test]
    fn an_icon_goes_with_its_site() {
        let mut i = TabIcon::default();
        i.set("https://a.test".into(), Some("https://cdn.test/i.svg"), Instant::now());
        assert!(i.mark_at("https://a.test/b#c").is_some() && i.mark_at("http://a.test/").is_none() && i.mark_at("https://b.test/").is_none());
        assert_eq!(i.candidates("https://a.test", false), ["https://cdn.test/i.svg", "https://a.test/favicon.ico"]);
        assert_eq!(i.candidates("https://b.test", false), ["https://b.test/favicon.ico"]);
        assert_eq!((i.to_remember("https://a.test/"), i.to_remember("https://b.test/")), ("https://cdn.test/i.svg".into(), String::new()));
        i.set("https://a.test".into(), Some("data:image/png,x"), Instant::now());
        assert_eq!(i.to_remember("https://a.test/"), "");
        // What was written down is looked at again.
        let back = |icon| TabIcon::remembered("https://a.test/x", icon);
        assert_eq!(back("https://cdn.test/i.svg").candidates("https://a.test", false).len(), 2);
        assert!(back("").mark_at("https://a.test/").is_some());
        for bad in ["javascript:x", "http://127.0.0.1:8090/api/window/close", "http://a.test/i.png"] {
            assert_eq!(back(bad).candidates("https://a.test", false), ["https://a.test/favicon.ico"], "{bad}");
        }
    }
}
