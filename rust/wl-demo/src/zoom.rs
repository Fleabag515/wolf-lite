//! How big the pages of each site are shown. The shell sets it, and asks here for the level of
//! the page that is there; what isn't at 100% is kept in zoom.json.

#[cfg(any(target_os = "linux", test))]
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{blocking, data_dir, load_json, own, popups};

/// In percent.
pub const STEPS: [u16; 13] = [30, 50, 67, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300];
/// So many sites are remembered.
const MAX: usize = 500;

/// What a page's level is kept under. `own_pages`: what the addresses of WolfLite's own pages
/// start with. Empty: it has none, and stays at 100%.
pub fn site(url: &str, own_pages: &str) -> String {
    if !own_pages.is_empty() && url.starts_with(own_pages) {
        return own::BASE.to_string();
    }
    if !popups::is_web(url) {
        return url.split_once(':').map(|(scheme, _)| format!("{}:", scheme.to_ascii_lowercase())).unwrap_or_default();
    }
    // (`host` cuts an IPv6 address, [::1]:80, at its first colon)
    let rest = url.split_once("://").map_or("", |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    match host.find(']').filter(|_| host.starts_with('[')) {
        Some(end) => host[..=end].to_ascii_lowercase(),
        None => {
            let h = blocking::host(url);
            h.strip_prefix("www.").map(str::to_string).unwrap_or(h)
        }
    }
}

/// One step from `now`. by > 0: bigger, by < 0: smaller, 0: 100.
pub fn next(now: u16, by: i8) -> u16 {
    match by {
        0 => 100,
        1.. => STEPS.into_iter().find(|s| *s > now).unwrap_or(STEPS[STEPS.len() - 1]),
        _ => STEPS.into_iter().rev().find(|s| *s < now).unwrap_or(STEPS[0]),
    }
}

fn nearest(percent: u16) -> u16 {
    STEPS.into_iter().min_by_key(|s| s.abs_diff(percent)).unwrap_or(100)
}

/// Is it written down? (Not what is no site, "about:" say.)
fn is_kept(site: &str) -> bool {
    !site.is_empty() && site.len() <= 253 && !site.contains(char::is_whitespace) && !site.ends_with(':')
}

fn path() -> std::path::PathBuf {
    data_dir().join("zoom.json")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Site {
    pub site: String,
    pub percent: u16,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct File {
    sites: Vec<Site>,
}

/// The sites that aren't at 100%, the one changed last at the end.
#[derive(Default)]
pub struct Levels {
    sites: Vec<Site>,
    /// There is something new to write down.
    changed: bool,
    /// What was to be written down last isn't yet.
    unsaved: bool,
}

impl Levels {
    pub fn load() -> Self {
        let mut levels = Levels::default();
        for s in load_json::<File>(&path()).sites.into_iter().filter(|s| is_kept(&s.site)) {
            levels.set(&s.site, nearest(s.percent));
        }
        levels.changed = false;
        levels
    }

    pub fn of(&self, site: &str) -> u16 {
        self.sites.iter().find(|s| s.site == site).map_or(100, |s| s.percent)
    }

    /// (100 is what a site has that isn't there.)
    pub fn set(&mut self, site: &str, percent: u16) {
        if site.is_empty() || self.of(site) == percent {
            return;
        }
        self.sites.retain(|s| s.site != site);
        if percent != 100 {
            self.sites.push(Site { site: site.to_string(), percent });
            if self.sites.len() > MAX {
                self.sites.remove(0);
            }
        }
        self.changed = true;
    }

    pub fn kept(&self) -> Vec<Site> {
        self.sites.iter().filter(|s| is_kept(&s.site)).cloned().collect()
    }

    /// The file, if there is something new, or (`closing`) if the last try failed.
    pub fn to_write(&mut self, closing: bool) -> Option<Vec<u8>> {
        if !(self.changed || closing && self.unsaved) {
            return None;
        }
        (self.changed, self.unsaved) = (false, true);
        serde_json::to_vec(&File { sites: self.kept() }).ok()
    }

    /// It is on the disk (what changed since then isn't).
    pub fn written(&mut self) {
        self.unsaved = self.changed;
    }
}

/// Makes whole steps of a finely turning wheel or a touchpad.
#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
pub struct Wheel {
    sum: f64,
    at: Option<Instant>,
}

#[cfg(any(target_os = "linux", test))]
impl Wheel {
    /// `dy`: how far it turned, in notches; down is more than 0. The step to take, if any.
    pub fn turn(&mut self, dy: f64, now: Instant) -> i8 {
        let paused = self.at.replace(now).is_some_and(|t| now.duration_since(t) > Duration::from_millis(500));
        if paused || self.sum * dy < 0.0 {
            self.sum = 0.0;
        }
        self.sum += dy;
        // (ten times 0.1 is a little less than 1)
        if self.sum.abs() < 0.99 {
            return 0;
        }
        self.sum = 0.0;
        if dy < 0.0 { 1 } else { -1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::tests::turn;

    #[test]
    fn steps() {
        for w in STEPS.windows(2) {
            assert_eq!((next(w[0], 1), next(w[1], -1)), (w[1], w[0]));
        }
        assert_eq!((next(30, -1), next(300, 1)), (30, 300), "at either end nothing happens");
        assert!(STEPS.iter().all(|s| next(*s, 0) == 100));
        assert_eq!([33, 120, 1000, 0].map(nearest), [30, 125, 300, 30]);
    }

    #[test]
    fn sites() {
        let port = |url| site(url, "http://127.0.0.1:8090/");
        let scheme = |url| site(url, "wolf://localhost/");
        for (url, is) in [
            ("https://www.Example.com:8443/a", "example.com"),
            ("http://user@example.com/", "example.com"),
            ("https://example.com./", "example.com"),
            ("https://m.example.com/", "m.example.com"),
            ("http://[::1]:80/", "[::1]"),
            ("http://u@[::1]/", "[::1]"),
            ("http://127.0.0.1:3000/", "127.0.0.1"),
            ("http://127.0.0.1:80901/", "127.0.0.1"),
            ("http://127.0.0.1:8090@evil.test/", "evil.test"),
            ("about:blank", "about:"),
            ("chrome-extension://abc/x.html", "chrome-extension:"),
            ("", ""),
            ("https://", ""),
            ("http:///x", ""),
        ] {
            assert_eq!((port(url).as_str(), scheme(url).as_str()), (is, is), "{url}");
        }
        assert_eq!((port("http://127.0.0.1:8090/settings").as_str(), scheme("wolf://localhost/settings#x").as_str()), ("wolf://localhost", "wolf://localhost"));
        assert_eq!(scheme("wolf://localhost.evil.test/"), "wolf:");
    }

    #[test]
    fn levels() {
        let mut l = Levels::default();
        assert!(l.of("a.test") == 100 && l.to_write(true).is_none());
        l.set("a.test", 125);
        l.set("about:", 150);
        assert_eq!((l.of("a.test"), l.of("about:")), (125, 150));
        let file = l.to_write(false).unwrap();
        assert_eq!(String::from_utf8(file.clone()).unwrap(), r#"{"sites":[{"site":"a.test","percent":125}]}"#);
        assert!(l.to_write(false).is_none(), "nothing new");
        assert_eq!(l.to_write(true), Some(file), "it never got there: once more at the end");
        l.set("b.test", 90);
        l.written();
        assert!(l.unsaved && l.to_write(false).is_some(), "what changed in the meantime isn't lost");
        l.written();
        assert!(l.to_write(true).is_none());
        l.set("b.test", 90);
        l.set("c.test", 100);
        l.set("", 125);
        assert!(l.to_write(false).is_none() && l.of("") == 100, "no change");
        l.set("a.test", 100);
        assert_eq!((l.of("a.test"), l.kept()), (100, vec![Site { site: "b.test".into(), percent: 90 }]));
        for i in 0..MAX {
            l.set(&format!("{i}.test"), 110);
        }
        assert_eq!((l.kept().len(), l.of("b.test"), l.of("0.test")), (MAX, 100, 110), "the oldest goes");
    }

    #[test]
    fn what_is_in_the_file() {
        let _turn = turn();
        let load = |text: &str| {
            std::fs::write(path(), text).unwrap();
            Levels::load()
        };
        let aside = || std::fs::read_dir(data_dir()).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().starts_with("zoom.json.corrupt-")).map(|f| f.path()).collect::<Vec<_>>();
        assert!(Levels::load().kept().is_empty(), "there is none");
        assert!(load("").kept().is_empty() && load("{}").kept().is_empty() && aside().is_empty());
        for bad in [r#"{"sites":[{"site":"a.te"#, r#"{"sites":7}"#, r#"{"sites":[{"site":"a.test","percent":"125"}]}"#, r#"{"sites":[{"site":"a.test","percent":-5}]}"#] {
            assert!(load(bad).kept().is_empty(), "{bad}");
            assert!(!path().exists() && !aside().is_empty(), "it is set aside: {bad}");
            aside().into_iter().for_each(|f| std::fs::remove_file(f).unwrap());
        }
        let long = "a".repeat(254);
        let mut l = load(&format!(r#"{{"sites":[{{"site":"a.test","percent":200}},{{"site":"b.test","percent":120}},{{"site":"c.test","percent":101}},{{"site":"d d","percent":125}},{{"site":"{long}","percent":125}},{{"site":"about:","percent":125}},{{"site":"","percent":125}},{{"site":"a.test","percent":50}}]}}"#));
        assert_eq!(l.kept(), [("b.test", 125), ("a.test", 50)].map(|(s, percent)| Site { site: s.into(), percent }));
        assert!(l.to_write(true).is_none(), "nothing to write yet");
    }

    #[test]
    fn the_wheel() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut w = Wheel::default();
        let steps: Vec<i8> = (0..10).map(|i| w.turn(-0.1, ms(i))).collect();
        assert_eq!(steps, [0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!((w.turn(5.0, ms(20)), w.turn(0.5, ms(30))), (-1, 0), "one step, however far");
        assert_eq!((w.turn(-0.6, ms(40)), w.turn(-0.4, ms(50))), (0, 1), "the other way: from 0 again");
        assert_eq!((w.turn(0.6, ms(60)), w.turn(0.6, ms(561)), w.turn(0.6, ms(600))), (0, 0, -1), "and after a pause");
    }
}
