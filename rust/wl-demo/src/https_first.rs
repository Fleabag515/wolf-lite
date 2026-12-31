//! HTTPS first: an address without encryption (http) is tried with it (https), and if there is
//! no secure connection to be had, WolfLite says so before anything opens.
//!
//! Everything is decided and remembered here. The shell tells what the web engine does in a
//! tab, and does what it is told ([`Next`]). It asks from within the engine's own events: the
//! engine reports "cancelled" right after it was stopped, and if what was tried so far were
//! only noted later, a site that sends you back to http would go round for ever.
//!
//! `on` is said with every call: the switch in the settings, and not in a window that goes
//! through Tor (that has a stricter rule of its own: `encrypted_only` in the shell).

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

use url::{Host, Url};

/// The next time after so many without a click of yours, a site that jumps back to http gets the
/// warning. How long it takes over that doesn't matter ...
const JUMPS: usize = 2;
/// ... unless it leaves you in peace for so long: then it isn't going round.
const CALM: Duration = Duration::from_secs(60);
/// One address may lead on over so many others, and pages may send the tab around so often.
const HOPS: usize = 10;
const WARNINGS: usize = 200;

/// Why there is no secure connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Refused,
    Certificate,
    Slow,
    Back,
    Elsewhere,
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Why::Refused => "refused",
            Why::Certificate => "certificate",
            Why::Slow => "slow",
            Why::Back => "back",
            Why::Elsewhere => "elsewhere",
        }
    }
}

/// What the page `/insecure?n=ID` is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub url: String,
    pub host: String,
    pub why: Why,
}

/// A tab is on its way to an https address that was asked for as http.
#[derive(Debug)]
struct Try {
    /// Another one for each, and whenever it starts. None is used twice.
    n: u64,
    secure: String,
    /// Host and http address: of this one, and before it of those that led here.
    tried: Vec<(String, String)>,
    /// The engine is on its way there.
    started: bool,
    /// Something came back: an answer, a redirect, or a request for a password.
    answered: bool,
    /// It led on to another https address.
    led_on: bool,
    /// It ended without a page.
    over: bool,
    warned: bool,
    /// Only a jump within the page that is there: the engine won't start anything.
    here: bool,
}

/// What the shell does after the engine stopped at an http address.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Go { url: String, n: u64 },
    Warn { id: String, n: u64 },
    Nothing,
}

/// The tab was kept from going to this host over http.
#[derive(Debug)]
struct Jump {
    host: String,
    /// The host of the page that came instead. (An address without "www." often leads to the
    /// one with it, and if the page there jumps back, it is the same site.)
    led_to: Option<String>,
    at: Instant,
}

#[derive(Default)]
pub struct HttpsFirst {
    tries: HashMap<u64, Try>,
    /// Hosts you continued to without a secure connection. Never written down.
    continued: HashSet<String>,
    warnings: VecDeque<(String, Warning)>,
    /// For each tab, since you last clicked or typed an address.
    jumps: HashMap<u64, Vec<Jump>>,
    last: u64,
}

/// On this computer or your own network. (Nobody gives out certificates for those.)
fn is_near(ip: IpAddr) -> bool {
    let v4 = |ip: Ipv4Addr| ip.is_loopback() || ip.is_private() || ip.is_link_local();
    match ip {
        IpAddr::V4(ip) => v4(ip),
        IpAddr::V6(ip) => ip.is_loopback() || ip.segments()[0] & 0xfe00 == 0xfc00 || ip.segments()[0] & 0xffc0 == 0xfe80 || ip.to_ipv4_mapped().is_some_and(v4),
    }
}

/// For WebKit: has the page itself, not the frames in it, go to https instead of http, before
/// anything is sent. It leaves out the same addresses as [`secure_version`] (with a port of its
/// own WebKit does so anyway), so it needn't be switched off for them. That is for the whole
/// tab, and for an address in a frame it would let the page itself slip by.
pub fn webkit_rules() -> String {
    let names = ["localhost", "local", "internal", "test", "onion"].map(|end| format!("[^/:]*[.]{end}[.]?"));
    let numbers = [
        "127[.][0-9.]+", "10[.][0-9.]+", "172[.]1[6-9][.][0-9.]+", "172[.]2[0-9][.][0-9.]+", "172[.]3[01][.][0-9.]+", "192[.]168[.][0-9.]+", "169[.]254[.][0-9.]+",
        r"\[::1\]", r"\[f[cd][0-9a-f][0-9a-f]:[^/]*\]", r"\[fe[89ab][0-9a-f]:[^/]*\]",
        // (10.1.2.3 and so on, written as IPv6)
        r"\[::ffff:7f[0-9a-f][0-9a-f]:[^/]*\]", r"\[::ffff:a[0-9a-f][0-9a-f]:[^/]*\]", r"\[::ffff:ac1[0-9a-f]:[^/]*\]", r"\[::ffff:c0a8:[^/]*\]", r"\[::ffff:a9fe:[^/]*\]",
    ];
    let rule = |filter: String, action: &str| serde_json::json!({ "trigger": { "url-filter": filter, "resource-type": ["document"], "load-context": ["top-frame"] }, "action": { "type": action } });
    let near = ["[^/:.]+[.]?"].into_iter().chain(names.iter().map(String::as_str)).chain(numbers);
    let rules: Vec<_> = std::iter::once(rule("^http://".into(), "make-https")).chain(near.map(|host| rule(format!("^http://([^/@]*@)?{host}/"), "ignore-previous-rules"))).collect();
    serde_json::json!(rules).to_string()
}

/// The same address with https, unless it is one that is opened as it is: with a port of its
/// own, on your own network, or with a name that no public site can have.
pub fn secure_version(url: &str) -> Option<String> {
    let mut url = Url::parse(url).ok().filter(|u| u.scheme() == "http" && u.port().is_none())?;
    let as_it_is = match url.host()? {
        Host::Ipv4(ip) => is_near(ip.into()),
        Host::Ipv6(ip) => is_near(ip.into()),
        Host::Domain(name) => {
            let name = name.strip_suffix('.').unwrap_or(name);
            !name.contains('.') || [".localhost", ".local", ".internal", ".test", ".onion"].iter().any(|end| name.ends_with(end))
        }
    };
    url.set_scheme("https").ok().filter(|()| !as_it_is).map(|()| url.into())
}

fn host(url: &str) -> String {
    Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()
}

/// The same address, whatever follows its '#'?
pub fn same(a: &str, b: &str) -> bool {
    let page = |u: &str| {
        let mut u = Url::parse(u).ok()?;
        u.set_fragment(None);
        Some(u)
    };
    page(a).zip(page(b)).is_some_and(|(a, b)| a == b)
}

/// Is `to` a place in the page that is `shown`?
fn within(shown: &str, to: &str) -> bool {
    to.contains('#') && same(shown, to)
}

impl HttpsFirst {
    /// Is this address to be tried with https first?
    pub fn must(&self, on: bool, url: &str) -> bool {
        on && secure_version(url).is_some() && !self.continued.contains(&host(url))
    }

    /// The same, whether you continued to its host or not. For a website's small windows: if
    /// that made a difference, the website could tell.
    pub fn could(&self, on: bool, url: &str) -> bool {
        on && secure_version(url).is_some()
    }

    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn enter(&mut self, tab: u64, url: &str, mut tried: Vec<(String, String)>, shown: &str) -> (String, u64) {
        let secure = secure_version(url).unwrap_or_else(|| url.to_string());
        // (while a try is on, what the tab shows is only where it is going)
        let here = within(shown, &secure) && self.bar(tab, shown).is_none();
        tried.push((host(url), url.to_string()));
        let n = self.number();
        self.tries.insert(tab, Try { n, secure: secure.clone(), tried, started: false, answered: false, led_on: false, over: false, warned: false, here });
        (secure, n)
    }

    fn note(&mut self, tab: u64, url: &str, now: Instant) {
        self.jumps.entry(tab).or_default().push(Jump { host: host(url), led_to: None, at: now });
    }

    /// Does the page that is `shown` belong to a site that goes round between http and https?
    fn goes_round(&mut self, tab: u64, url: &str, shown: &str, now: Instant) -> bool {
        let jumps = self.jumps.entry(tab).or_default();
        if jumps.last().is_some_and(|j| now.duration_since(j.at) >= CALM) {
            jumps.clear();
        }
        // Only its own secure page can send you back. (The address may be another one each time.)
        let (to, from) = (host(url), if shown.starts_with("https:") { host(shown) } else { String::new() });
        let own = |j: &&Jump| j.host == to && !from.is_empty() && (from == to || j.led_to.as_ref() == Some(&from));
        jumps.iter().filter(own).count() >= JUMPS || jumps.len() >= HOPS
    }

    /// WolfLite sends the tab to this address. `shown`: the page that is there. Returns where
    /// it goes instead.
    pub fn begin(&mut self, on: bool, tab: u64, url: &str, shown: &str, now: Instant) -> String {
        self.jumps.remove(&tab);
        if !self.must(on, url) {
            self.tries.remove(&tab);
            return url.to_string();
        }
        self.note(tab, url, now);
        self.enter(tab, url, Vec::new(), shown).0
    }

    /// The engine was stopped on its way to an http address. `redirected`: another address led
    /// there. `clicked`: this way began with a click of yours, or an address you typed.
    #[allow(clippy::too_many_arguments)]
    pub fn met(&mut self, on: bool, tab: u64, url: &str, redirected: bool, clicked: bool, shown: &str, now: Instant) -> Next {
        if !self.must(on, url) {
            return Next::Nothing;
        }
        // (The way to an address you typed is noted already.)
        if clicked && !(redirected && self.running(tab).is_some()) {
            self.jumps.remove(&tab);
        }
        if redirected {
            let tried = self.tries.get_mut(&tab).filter(|t| t.started).map(|t| std::mem::take(&mut t.tried)).unwrap_or_default();
            let h = host(url);
            let before = tried.iter().find(|(t, _)| *t == h).or(tried.last().filter(|_| tried.len() >= HOPS)).cloned();
            if let Some((_, address)) = before {
                return self.back(tab, tried, &address);
            }
            if self.goes_round(tab, url, shown, now) {
                return self.back(tab, tried, url);
            }
            self.note(tab, url, now);
            let (url, n) = self.enter(tab, url, tried, shown);
            return Next::Go { url, n };
        }
        if self.goes_round(tab, url, shown, now) {
            return self.back(tab, Vec::new(), url);
        }
        self.note(tab, url, now);
        let (url, n) = self.enter(tab, url, Vec::new(), shown);
        Next::Go { url, n }
    }

    /// The answer to `url` came over http although the engine was to try https: where to send the
    /// tab once more, if that is what it is about.
    pub fn again(&self, tab: u64, url: &str) -> Option<(String, u64)> {
        let t = self.tries.get(&tab).filter(|t| t.started && !t.warned && t.tried.last().is_some_and(|(_, u)| u == url))?;
        Some((t.secure.clone(), t.n))
    }

    /// It was sent back to `url`. What is left of the try sees to it that the address bar says
    /// nothing wrong until the warning is there.
    fn back(&mut self, tab: u64, tried: Vec<(String, String)>, url: &str) -> Next {
        let (_, n) = self.enter(tab, url, tried, "");
        if let Some(t) = self.tries.get_mut(&tab) {
            (t.started, t.over, t.warned) = (true, true, true);
        }
        Next::Warn { id: self.warn(url, Why::Back), n }
    }

    fn warn(&mut self, url: &str, why: Why) -> String {
        let id = crate::random_name();
        // (as it is parsed: a character that turns the direction of the text around, say, could
        // make it look like another address)
        let plain = Url::parse(url).map_or_else(|_| url.to_string(), String::from);
        self.warnings.push_back((id.clone(), Warning { url: plain, host: host(url), why }));
        if self.warnings.len() > WARNINGS {
            self.warnings.pop_front();
        }
        id
    }

    /// The tab goes somewhere: to one of `going`. Returns a number if that is what is tried.
    pub fn started(&mut self, tab: u64, going: &[&str]) -> Option<u64> {
        // (WebKit's own error page begins without saying where)
        if going.is_empty() || going.iter().any(|u| self.warning_at(u).is_some()) {
            return None;
        }
        let n = self.last + 1;
        let t = self.tries.get_mut(&tab)?;
        if !t.warned && going.iter().any(|u| same(u, &t.secure)) {
            self.last = n;
            (t.n, t.started) = (n, true);
            (t.answered, t.led_on, t.over, t.here) = (false, false, false, false);
            return Some(n);
        }
        // (else it is an older one that only begins now)
        if t.started || t.over || t.here {
            self.tries.remove(&tab);
        }
        None
    }

    fn running(&mut self, tab: u64) -> Option<&mut Try> {
        self.tries.get_mut(&tab).filter(|t| t.started)
    }

    pub fn answered(&mut self, tab: u64, led_on: bool) {
        if let Some(t) = self.running(tab) {
            t.answered = true;
            t.led_on |= led_on;
        }
    }

    /// A page is there.
    pub fn arrived(&mut self, tab: u64, url: &str) {
        for j in self.jumps.get_mut(&tab).into_iter().flatten().filter(|j| j.led_to.is_none()) {
            j.led_to = Some(host(url));
        }
        // (after it is over, the engine's error page has the same address)
        if self.running(tab).is_some_and(|t| !(t.over && same(url, &t.secure))) {
            self.tries.remove(&tab);
        }
    }

    /// It ended without a page, and there is nothing to warn of: a download, say.
    pub fn over(&mut self, tab: u64) {
        if let Some(t) = self.running(tab) {
            t.over = true;
        }
    }

    /// There is no secure connection. Returns the warning to show, once.
    pub fn failed(&mut self, tab: u64, why: Why) -> Option<(String, u64)> {
        let t = self.running(tab).filter(|t| !t.warned)?;
        (t.over, t.warned) = (true, true);
        let (n, why) = (t.n, if t.led_on { Why::Elsewhere } else { why });
        let url = t.tried.last()?.1.clone();
        Some((self.warn(&url, why), n))
    }

    /// The time for try `n` is up.
    pub fn late(&mut self, tab: u64, n: u64) -> Option<(String, u64)> {
        self.running(tab).filter(|t| t.n == n && !t.answered && !t.over)?;
        self.failed(tab, Why::Slow)
    }

    /// Is this what the tab is still about?
    pub fn current(&self, tab: u64, n: u64) -> bool {
        self.tries.get(&tab).is_some_and(|t| t.n == n)
    }

    /// The try whose address, or that of one that led to it, is the one that the tab shows.
    fn shown(&self, tab: u64, shown: &str) -> Option<(&Try, &str)> {
        let t = self.tries.get(&tab).filter(|t| !t.here)?;
        t.tried.iter().rev().find(|(_, u)| secure_version(u).as_deref() == Some(shown)).map(|(_, u)| (t, u.as_str()))
    }

    /// No page has come from the address that the tab shows: "trying", or "failed" if none will.
    pub fn bar(&self, tab: u64, shown: &str) -> Option<&'static str> {
        self.shown(tab, shown).map(|(t, _)| if t.over { "failed" } else { "trying" })
    }

    /// The http address behind what the tab shows, to come back to.
    pub fn asked_for(&self, tab: u64, shown: &str) -> Option<String> {
        self.warning_at(shown).map(|(_, w)| w.url.clone()).or_else(|| self.shown(tab, shown).map(|(_, u)| u.to_string()))
    }

    pub fn warning(&self, id: &str) -> Option<&Warning> {
        self.warnings.iter().find(|(i, _)| i == id).map(|(_, w)| w)
    }

    /// The warning that this address shows (`…/insecure?n=ID`), and its id.
    pub fn warning_at<'a>(&self, url: &'a str) -> Option<(&'a str, &Warning)> {
        let id = url.split_once("/insecure?n=")?.1.split(['&', '#']).next()?;
        self.warning(id).map(|w| (id, w))
    }

    /// You continue anyway, to all of this host. Returns the address.
    pub fn go_on(&mut self, id: &str) -> Option<String> {
        let w = self.warning(id)?.clone();
        self.continued.insert(w.host);
        Some(w.url)
    }

    /// The tab is gone.
    pub fn forget(&mut self, tab: u64) {
        self.tries.remove(&tab);
        self.jumps.remove(&tab);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTTP: &str = "http://bank.example/a?b=c#d";
    const HTTPS: &str = "https://bank.example/a?b=c#d";

    fn new() -> (HttpsFirst, Instant) {
        (HttpsFirst::default(), Instant::now())
    }
    /// A tab for which HTTP was typed, and the engine is on its way.
    fn on_its_way() -> (HttpsFirst, Instant, u64) {
        let (mut h, now) = new();
        assert_eq!(h.begin(true, 1, HTTP, "", now), HTTPS);
        let n = h.started(1, &[HTTPS]).unwrap();
        (h, now, n)
    }
    fn about(h: &HttpsFirst, next: Next) -> Warning {
        let Next::Warn { id, n } = next else { panic!("no warning: {next:?}") };
        assert!(h.current(1, n));
        h.warning(&id).unwrap().clone()
    }
    fn goes(next: Next) -> String {
        let Next::Go { url, .. } = next else { panic!("{next:?}") };
        url
    }

    #[test]
    fn what_is_near_or_has_a_port_is_opened_as_it_is() {
        for as_it_is in [
            "http://bank.example:8080/", "http://bank.example:443/", "http://localhost/", "http://LOCALHOST/", "http://a.localhost/", "http://router/", "http://router./", "http://nas.local/", "http://nas.local./",
            "http://x.internal/", "http://x.test/", "http://abc.onion/", "http://127.0.0.1/", "http://127.1/", "http://127.9.9.9/", "http://10.1.2.3/", "http://172.16.0.1/", "http://172.31.255.255/",
            "http://192.168.1.1/", "http://169.254.1.1/", "http://[::1]/", "http://[fd00::1]/", "http://[fc00::1]/", "http://[fe80::1]/", "http://[::ffff:10.0.0.1]/", "http://[::ffff:127.0.0.1]/",
            "https://bank.example/", "about:blank", "wolf://localhost/start", "ftp://bank.example/", "nonsense", "", "http://",
        ] {
            assert_eq!(secure_version(as_it_is), None, "{as_it_is}");
        }
        for (http, https) in [
            (HTTP, HTTPS), ("http://bank.example:80/", "https://bank.example/"), ("HTTP://Bank.Example", "https://bank.example/"), ("http://me:pw@bank.example/x", "https://me:pw@bank.example/x"),
            ("http://172.32.0.1/", "https://172.32.0.1/"), ("http://172.15.0.1/", "https://172.15.0.1/"), ("http://11.0.0.1/", "https://11.0.0.1/"), ("http://local.example/", "https://local.example/"),
            ("http://localhost.evil.example/", "https://localhost.evil.example/"), ("http://localhost@evil.example/", "https://localhost@evil.example/"), ("http://notlocal.example./", "https://notlocal.example./"),
            ("http://[2001:db8::1]/", "https://[2001:db8::1]/"), ("http://[::ffff:8.8.8.8]/", "https://[::ffff:808:808]/"), ("http://b\u{fc}cher.example/", "https://xn--bcher-kva.example/"),
        ] {
            assert_eq!(secure_version(http).as_deref(), Some(https), "{http}");
        }
    }

    #[test]
    fn a_page_that_comes_ends_it() {
        let (mut h, _, n) = on_its_way();
        assert_eq!(h.bar(1, HTTPS), Some("trying"));
        assert_eq!(h.asked_for(1, HTTPS).as_deref(), Some(HTTP));
        h.arrived(1, HTTPS);
        assert!(!h.current(1, n));
        assert_eq!((h.bar(1, HTTPS), h.asked_for(1, HTTPS)), (None, None));
        assert_eq!(h.failed(1, Why::Refused), None);
    }

    #[test]
    fn what_an_older_navigation_does_is_not_taken_for_it() {
        let (mut h, now) = new();
        h.begin(true, 1, HTTP, "https://old.example/", now);
        h.answered(1, true);
        h.over(1);
        h.arrived(1, "https://old.example/");
        assert_eq!(h.failed(1, Why::Refused), None);
        assert_eq!(h.late(1, 1), None);
        assert_eq!(h.started(1, &["https://old.example/next"]), None);
        assert_eq!(h.started(1, &[]), None);
        assert_eq!(h.bar(1, HTTPS), Some("trying"));
        assert!(h.started(1, &["https://a-frame.example/", "https://bank.example/a?b=c"]).is_some(), "whatever follows the '#'");
        assert_eq!(h.started(1, &["https://other.example/"]), None);
        assert_eq!(h.bar(1, HTTPS), None, "you went elsewhere");
    }

    #[test]
    fn a_cancel_report_right_after_being_stopped_changes_nothing() {
        let (mut h, now, _) = on_its_way();
        let next = h.met(true, 1, "http://other.example/", true, false, "", now);
        h.over(1);
        let Next::Go { url, n } = next else { panic!() };
        assert_eq!((url.as_str(), h.current(1, n)), ("https://other.example/", true));
        assert_eq!(h.bar(1, HTTPS), Some("trying"), "the tab still shows where the way began");
        h.started(1, &["https://other.example/"]).unwrap();
        let next = h.met(true, 1, HTTP, true, false, "", now);
        assert_eq!(about(&h, next).why, Why::Back);
    }

    #[test]
    fn sent_back_to_http_warns_with_the_address_that_was_asked_for() {
        let (mut h, now, _) = on_its_way();
        let next = h.met(true, 1, "http://bank.example/login", true, false, "", now);
        assert_eq!(about(&h, next), Warning { url: HTTP.into(), host: "bank.example".into(), why: Why::Back });
        assert_eq!(h.bar(1, HTTPS), Some("failed"));
        assert_eq!(h.failed(1, Why::Refused), None, "one warning is enough");

        // https://b leads to http://a, and that comes back too
        let (mut h, now) = new();
        assert_eq!(goes(h.met(true, 1, "http://a.example/", true, false, "", now)), "https://a.example/");
        h.started(1, &["https://a.example/"]).unwrap();
        let next = h.met(true, 1, "http://a.example/2", true, false, "", now);
        assert_eq!(about(&h, next).url, "http://a.example/");
    }

    #[test]
    fn it_may_not_lead_on_for_ever() {
        let (mut h, now) = new();
        h.begin(true, 1, "http://h0.example/", "", now);
        for i in 1..10 {
            h.started(1, &[&format!("https://h{}.example/", i - 1)]).unwrap();
            assert_eq!(goes(h.met(true, 1, &format!("http://h{i}.example/"), true, false, "", now)), format!("https://h{i}.example/"));
        }
        h.started(1, &["https://h9.example/"]).unwrap();
        let next = h.met(true, 1, "http://h10.example/", true, false, "", now);
        assert_eq!(about(&h, next).url, "http://h9.example/");
    }

    #[test]
    fn a_page_that_jumps_back_by_itself_gets_the_warning() {
        let (mut h, now) = new();
        let jump = |h: &mut HttpsFirst, clicked, now| h.met(true, 1, HTTP, false, clicked, HTTPS, now);
        assert_eq!(goes(jump(&mut h, false, now)), HTTPS);
        assert_eq!(goes(jump(&mut h, false, now)), HTTPS);
        let next = jump(&mut h, false, now);
        assert_eq!(about(&h, next).why, Why::Back);
        assert_eq!(goes(jump(&mut h, true, now)), HTTPS, "you clicked a link");
        assert_eq!(goes(jump(&mut h, false, now)), HTTPS);
        assert_eq!(goes(jump(&mut h, false, now + Duration::from_secs(61))), HTTPS, "it left you in peace for a while");
        assert_eq!(goes(h.met(true, 2, HTTP, false, false, HTTPS, now)), HTTPS, "another tab");
    }

    #[test]
    fn a_slow_one_does_not_get_round_that() {
        let (mut h, now) = new();
        h.begin(true, 1, HTTP, "", now);
        let mut jump = |s| h.met(true, 1, HTTP, false, false, HTTPS, now + Duration::from_secs(s));
        assert_eq!(goes(jump(50)), HTTPS);
        assert!(matches!(jump(100), Next::Warn { .. }));
    }

    /// http://good, which leads to https://www, where the page wants http://good.
    #[test]
    fn nor_does_a_site_that_leads_to_another_name_of_its() {
        let (mut h, now) = new();
        h.begin(true, 1, "http://good.example/", "", now);
        for _ in 0..2 {
            h.started(1, &["https://good.example/"]).unwrap();
            h.answered(1, true);
            h.arrived(1, "https://www.good.example/");
            let next = h.met(true, 1, "http://good.example/", false, false, "https://www.good.example/", now);
            if let Next::Warn { .. } = next {
                return assert_eq!(about(&h, next), Warning { url: "http://good.example/".into(), host: "good.example".into(), why: Why::Back });
            }
        }
        panic!("it goes round for ever");
    }

    #[test]
    fn nor_one_whose_secure_pages_redirect_to_http_each_time() {
        let (mut h, now) = new();
        let mut next = Next::Nothing;
        for i in 0..3 {
            // https://good/ has a script that goes to https://www, which redirects to http://good/
            h.started(1, &["https://www.good.example/"]);
            next = h.met(true, 1, "http://good.example/", true, false, "https://good.example/", now);
            assert_eq!(matches!(next, Next::Warn { .. }), i == 2, "{i}");
            if i < 2 {
                h.started(1, &["https://good.example/"]);
                h.arrived(1, "https://good.example/");
            }
        }
        assert_eq!(about(&h, next).why, Why::Back);
        for _ in 0..5 {
            h.started(1, &["https://www.good.example/"]);
            assert_eq!(goes(h.met(true, 1, "http://good.example/", true, true, "https://good.example/", now)), "https://good.example/", "you clicked");
            h.started(1, &["https://good.example/"]);
            h.arrived(1, "https://good.example/");
        }
    }

    #[test]
    fn another_address_each_time_is_no_way_round_that() {
        let (mut h, now) = new();
        h.begin(true, 1, "http://bank.example/", "", now);
        let mut jump = |i: u32| h.met(true, 1, &format!("http://bank.example/?{i}"), false, false, &format!("https://bank.example/?{}", i - 1), now);
        goes(jump(1));
        let next = jump(2);
        assert_eq!(about(&h, next), Warning { url: "http://bank.example/?2".into(), host: "bank.example".into(), why: Why::Back });
        // Nor are two sites that send you to each other.
        let (mut h, now) = new();
        let mut jump = |i: usize| h.met(true, 1, ["http://a.example/", "http://b.example/"][i % 2], false, false, ["https://b.example/", "https://a.example/"][i % 2], now);
        (0..10).for_each(|i| drop(goes(jump(i))));
        let next = jump(10);
        assert_eq!(about(&h, next).why, Why::Back);
    }

    #[test]
    fn only_the_site_itself_can_send_you_back() {
        let (mut h, now) = new();
        for from in ["https://shortener.example/x", "http://bank.example/", "wolf://localhost/start", "", "https://shortener.example/x"] {
            assert_eq!(goes(h.met(true, 1, HTTP, false, false, from, now)), HTTPS, "{from}");
        }
    }

    #[test]
    fn a_try_that_never_begins_changes_nothing() {
        let (mut h, now) = new();
        h.begin(true, 1, HTTP, "https://other.example/", now);
        assert_eq!(h.bar(1, "https://other.example/"), None, "with the old address back, nothing is said of it");
        assert!(h.started(1, &[HTTPS]).is_some(), "it may still begin");
    }

    #[test]
    fn an_answer_that_came_over_http_is_asked_for_again() {
        let (mut h, _, n) = on_its_way();
        assert_eq!(h.again(1, "http://other.example/"), None);
        assert_eq!(h.again(2, HTTP), None);
        assert_eq!(h.again(1, HTTP), Some((HTTPS.into(), n)));
        h.failed(1, Why::Slow);
        assert_eq!(h.again(1, HTTP), None);
    }

    #[test]
    fn small_windows_are_told_nothing_of_where_you_continued() {
        let (mut h, ..) = on_its_way();
        let (id, _) = h.failed(1, Why::Refused).unwrap();
        h.go_on(&id);
        assert_eq!((h.must(true, HTTP), h.could(true, HTTP)), (false, true));
        assert!(!h.could(false, HTTP) && !h.could(true, "http://10.1.2.3/") && !h.could(true, HTTPS));
    }

    #[test]
    fn an_address_cannot_pretend_to_be_another() {
        let (mut h, now) = new();
        h.begin(true, 1, "http://closes.example/<b>\u{202e}gnp.exe", "", now);
        h.started(1, &["https://closes.example/<b>\u{202e}gnp.exe"]).unwrap();
        let (id, _) = h.failed(1, Why::Refused).unwrap();
        assert_eq!(h.warning(&id).unwrap().url, "http://closes.example/%3Cb%3E%E2%80%AEgnp.exe");
    }

    #[test]
    fn slow_is_only_what_never_answered() {
        let (mut h, _, n) = on_its_way();
        assert_eq!(h.late(1, n + 7), None);
        let (id, m) = h.late(1, n).unwrap();
        assert_eq!((h.warning(&id).unwrap().why, m), (Why::Slow, n));
        assert_eq!(h.late(1, n), None);

        let (mut h, _, n) = on_its_way();
        h.answered(1, false);
        assert_eq!(h.late(1, n), None);
        let (mut h, _, n) = on_its_way();
        h.over(1);
        assert_eq!(h.late(1, n), None);
        let (mut h, now, n) = on_its_way();
        h.begin(true, 1, "http://other.example/", "", now);
        assert!(!h.current(1, n));
        assert_eq!(h.late(1, n), None);
    }

    #[test]
    fn a_failure_is_told_once_and_why() {
        let (mut h, ..) = on_its_way();
        h.over(1);
        assert_eq!(h.bar(1, HTTPS), Some("failed"));
        let (id, _) = h.failed(1, Why::Certificate).unwrap();
        assert_eq!(*h.warning(&id).unwrap(), Warning { url: HTTP.into(), host: "bank.example".into(), why: Why::Certificate });
        assert_eq!(h.failed(1, Why::Refused), None);

        let (mut h, ..) = on_its_way();
        h.answered(1, true);
        let (id, _) = h.failed(1, Why::Refused).unwrap();
        assert_eq!(h.warning(&id).unwrap().why, Why::Elsewhere);
    }

    #[test]
    fn the_error_page_can_be_loaded_again() {
        let (mut h, _, n) = on_its_way();
        h.over(1);
        assert_eq!(h.started(1, &[]), None, "WebKit's error page");
        h.arrived(1, HTTPS);
        assert_eq!(h.bar(1, HTTPS), Some("failed"), "it has the address, but isn't the page");
        let again = h.started(1, &[HTTPS]).unwrap();
        assert!(again > n);
        assert_eq!(h.bar(1, HTTPS), Some("trying"));
        assert!(h.failed(1, Why::Refused).is_some());
    }

    #[test]
    fn a_jump_within_the_page_is_not_a_try() {
        let (mut h, now) = new();
        assert_eq!(h.begin(true, 1, HTTP, "https://bank.example/a?b=c", now), HTTPS);
        assert_eq!((h.bar(1, HTTPS), h.asked_for(1, HTTPS)), (None, None));
        h.begin(true, 1, "http://bank.example/a", "https://bank.example/a", now);
        assert_eq!(h.bar(1, "https://bank.example/a"), Some("trying"), "that loads it anew");
    }

    #[test]
    fn continuing_is_for_that_host_and_returns_the_very_address() {
        let (mut h, now, _) = on_its_way();
        let (id, _) = h.failed(1, Why::Refused).unwrap();
        let at = format!("wolf://localhost/insecure?n={id}");
        assert_eq!(h.asked_for(1, &at).as_deref(), Some(HTTP));
        assert_eq!(h.started(1, &[&at]), None);
        assert_eq!(h.warning_at("wolf://localhost/insecure?n=x"), None);
        assert_eq!(h.go_on("x"), None);
        assert_eq!(h.go_on(&id).as_deref(), Some(HTTP));
        assert!(!h.must(true, "http://bank.example/other"));
        assert!(h.must(true, "http://www.bank.example/"));
        assert_eq!(h.begin(true, 1, HTTP, "", now), HTTP);
        assert_eq!(h.met(true, 1, HTTP, false, false, "", now), Next::Nothing);
        assert_eq!(h.bar(1, HTTP), None);
    }

    #[test]
    fn switched_off_it_does_nothing() {
        let (mut h, now) = new();
        assert!(!h.must(false, HTTP));
        assert_eq!(h.begin(false, 1, HTTP, "", now), HTTP);
        assert_eq!(h.met(false, 1, HTTP, false, false, "", now), Next::Nothing);
        assert_eq!(h.started(1, &[HTTP]), None);
        assert_eq!(h.failed(1, Why::Refused), None);
    }

    #[test]
    fn only_so_many_warnings_are_kept() {
        let (mut h, _) = new();
        let ids: Vec<String> = (0..201).map(|i| h.warn(&format!("http://h{i}.example/"), Why::Slow)).collect();
        assert!(h.warning(&ids[0]).is_none() && h.warning(&ids[1]).is_some() && h.warning(&ids[200]).is_some());
    }
}
