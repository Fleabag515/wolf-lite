//! Which login belongs to which page.

use crate::types::{Error, Match};
use unicode_script::{Script, UnicodeScript};
use url::{Host, Url};

/// What counts of an address: the host, and the port if it is an unusual one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Site {
    pub host: String,
    pub port: Option<u16>,
    /// A name, not an IP address: only names have other hosts of the same site.
    name: bool,
}

impl Site {
    fn of(url: &Url) -> Option<Self> {
        if !matches!(url.scheme(), "https" | "http") {
            return None;
        }
        let host = url.host()?;
        // ("a.test." is another name than "a.test" to a browser, and nobody's login page)
        let text = host.to_string();
        if text.is_empty() || text.ends_with('.') {
            return None;
        }
        Some(Self { host: text, port: url.port(), name: matches!(host, Host::Domain(_)) })
    }

    /// Of an address that a login was saved with. One without "https://" will do.
    pub fn saved(address: &str) -> Option<Self> {
        let address = address.trim();
        if address.contains("://") {
            return Self::of(&Url::parse(address).ok()?);
        }
        Self::of(&Url::parse(&format!("https://{address}")).ok()?)
    }

    /// Of a page that a password is to be filled into: it has to be encrypted, or on this computer.
    pub fn page(origin: &str) -> Result<Self, Error> {
        let url = Url::parse(origin).map_err(|_| Error::WrongSite)?;
        let here = match url.host() {
            Some(Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        };
        match url.scheme() {
            "https" => {}
            "http" if here => {}
            "http" => return Err(Error::NotSecure),
            _ => return Err(Error::WrongSite),
        }
        Self::of(&url).ok_or(Error::WrongSite)
    }

    /// The part that somebody can register: "a.co.uk" of "login.a.co.uk". On the public suffix
    /// list github.io is like co.uk, so that one user's page there isn't another's.
    fn registrable(&self) -> Option<&str> {
        let domain = psl::domain(self.host.as_bytes()).filter(|_| self.name)?;
        // (names that aren't on the list, as in a home network, could be anybody's)
        if !domain.suffix().is_known() {
            return None;
        }
        std::str::from_utf8(domain.as_bytes()).ok()
    }

    /// How a login that was saved for `self` fits `page`.
    pub fn fits(&self, page: &Site) -> Option<Match> {
        if self.port != page.port {
            None
        } else if self.host == page.host {
            Some(Match::Same)
        } else {
            let site = self.registrable()?;
            (page.registrable() == Some(site)).then_some(Match::OtherHost)
        }
    }
}

/// The best fit of all addresses of a login.
pub fn fits(saved: &[String], page: &Site) -> Option<Match> {
    saved.iter().filter_map(|u| Site::saved(u)?.fits(page)).min()
}

/// A host for people to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownHost {
    /// With "xn--" decoded.
    pub text: String,
    /// It has letters in it that may be there to look like another name. Say so, and show
    /// `ascii` as well.
    pub suspicious: bool,
    pub ascii: String,
}

pub fn show_host(host: &str) -> ShownHost {
    let (text, decoded) = idna::domain_to_unicode(host);
    let ascii = idna::domain_to_ascii(host).unwrap_or_else(|_| host.to_owned());
    let suspicious = decoded.is_err() || text.split('.').any(|label| suspicious(label, &text));
    ShownHost { text, suspicious, ascii }
}

fn suspicious(label: &str, host: &str) -> bool {
    let mut scripts: Vec<Script> = Vec::new();
    for script in label.chars().map(|c| c.script()) {
        if !matches!(script, Script::Common | Script::Inherited) && !scripts.contains(&script) {
            scripts.push(script);
        }
    }
    use Script::*;
    // How Japanese, Chinese and Korean are written.
    let together: [&[Script]; 3] =
        [&[Latin, Han, Hiragana, Katakana], &[Latin, Han, Bopomofo], &[Latin, Han, Hangul]];
    if scripts.len() > 1 && !together.iter().any(|t| scripts.iter().all(|s| t.contains(s))) {
        return true;
    }
    // A name all in Cyrillic or Greek, but only of letters that look like Latin ones, under an
    // ending in Latin letters.
    const LIKE_LATIN: &str = "асԁеһіјӏорԛѕԝхуъьҽпгѵѡոαικνορτυω";
    let ending = host.rsplit('.').next().unwrap_or("");
    matches!(scripts[..], [Cyrillic | Greek | Armenian])
        && ending.is_ascii()
        && label.chars().all(|c| c.is_ascii() || LIKE_LATIN.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fit(saved: &str, page: &str) -> Result<Option<Match>, Error> {
        Ok(fits(&[saved.to_owned()], &Site::page(page)?))
    }

    #[test]
    fn only_the_right_site() {
        for (saved, page, want) in [
            ("https://a.com/login?x", "https://a.com", Some(Match::Same)),
            ("a.com", "https://A.com/other", Some(Match::Same)),
            ("http://a.com/", "https://a.com", Some(Match::Same)), // an old bookmark, a safe page
            ("https://a.com", "https://www.a.com", Some(Match::OtherHost)),
            ("https://login.a.co.uk", "https://a.co.uk", Some(Match::OtherHost)),
            // look-alikes
            ("https://a.com", "https://a.com.evil.net", None),
            ("https://a.com", "https://evil-a.com", None),
            ("https://a.com", "https://a.com@evil.net/", None),
            ("https://a.com", "https://evil.net/a.com", None),
            ("https://a.com", "https://a.co", None),
            ("https://apple.com", "https://аррӏе.com", None),
            ("https://a.co.uk", "https://b.co.uk", None),
            // everybody can have a page there
            ("https://me.github.io", "https://me.github.io/x", Some(Match::Same)),
            ("https://me.github.io", "https://you.github.io", None),
            ("https://me.github.io", "https://github.io", None),
            ("https://me.github.io", "https://x.me.github.io", Some(Match::OtherHost)),
            // ports
            ("https://a.com:443", "https://a.com", Some(Match::Same)),
            ("https://a.com:8443", "https://a.com", None),
            ("https://a.com", "https://a.com:8443", None),
            ("https://a.com:8443", "https://www.a.com:8443", Some(Match::OtherHost)),
            // IP addresses, and names that nobody registered
            ("https://192.168.1.1", "https://192.168.1.1", Some(Match::Same)),
            ("https://192.168.1.1", "https://192.168.1.2", None),
            ("https://1.192.168.1", "https://2.192.168.1", None),
            ("https://[::1]:8", "http://[::1]:8", Some(Match::Same)),
            ("https://a.router.lan", "https://b.router.lan", None),
            ("https://router.lan", "https://router.lan", Some(Match::Same)),
            ("http://localhost:3000", "http://localhost:3000", Some(Match::Same)),
            ("http://localhost:3000", "http://localhost:4000", None),
            ("android://x@com.a/", "https://a.com", None),
            ("", "https://a.com", None),
        ] {
            assert_eq!(fit(saved, page), Ok(want), "{saved} on {page}");
        }
    }

    #[test]
    fn only_pages_that_are_safe() {
        for page in ["http://a.com", "http://127.0.0.1.evil.net", "http://localhost.evil.net", "http://192.168.1.1"] {
            assert_eq!(fit("http://a.com", page), Err(Error::NotSecure), "{page}");
        }
        for page in ["null", "", "about:blank", "file:///etc/passwd", "data:text/html,a.com", "blob:https://a.com/1", "ftp://a.com", "https://a.com."] {
            assert_eq!(fit("https://a.com", page), Err(Error::WrongSite), "{page}");
        }
    }

    #[test]
    fn names_for_people() {
        let shown = |h: &str| (show_host(h).text, show_host(h).suspicious);
        assert_eq!(shown("a.com"), ("a.com".into(), false));
        assert_eq!(shown("xn--mnchen-3ya.de"), ("münchen.de".into(), false));
        assert_eq!(shown("xn--80ak6aa92e.com"), ("аррӏе.com".into(), true)); // all Cyrillic
        assert!(show_host("pаypal.com").suspicious); // one Cyrillic letter
        assert_eq!(show_host("pаypal.com").ascii, "xn--pypal-4ve.com");
        assert!(!show_host("яндекс.com").suspicious);
        assert!(!show_host("東京タワー.jp").suspicious);
    }
}
