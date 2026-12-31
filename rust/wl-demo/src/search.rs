//! The search engine: which ones there are, their addresses, and one of your own.
//! Pages never build a search address themselves, they ask /api/search. So what you chose
//! counts at once everywhere, and the encoding is in one place.

use crate::Settings;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(from = "String", into = "&'static str")]
pub enum Engine {
    #[default]
    DuckDuckGo,
    Brave,
    Startpage,
    Google,
    Bing,
    /// The one in `Settings::search_custom`.
    Custom,
}

impl Engine {
    pub const ALL: [Engine; 6] = [Engine::DuckDuckGo, Engine::Brave, Engine::Startpage, Engine::Google, Engine::Bing, Engine::Custom];

    /// Its name in the settings file and in requests.
    pub fn name(self) -> &'static str {
        match self {
            Engine::DuckDuckGo => "duckduckgo",
            Engine::Brave => "brave",
            Engine::Startpage => "startpage",
            Engine::Google => "google",
            Engine::Bing => "bing",
            Engine::Custom => "custom",
        }
    }

    pub fn named(name: &str) -> Option<Engine> {
        Engine::ALL.into_iter().find(|e| e.name() == name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Engine::DuckDuckGo => "DuckDuckGo",
            Engine::Brave => "Brave Search",
            Engine::Startpage => "Startpage",
            Engine::Google => "Google",
            Engine::Bing => "Bing",
            Engine::Custom => "Custom",
        }
    }

    /// Whether it has search predictions (see `suggest::web`).
    pub fn predicts(self) -> bool {
        !matches!(self, Engine::Startpage | Engine::Custom)
    }

    fn template(self) -> &'static str {
        match self {
            Engine::DuckDuckGo => "https://duckduckgo.com/?q=%s",
            Engine::Brave => "https://search.brave.com/search?q=%s",
            Engine::Startpage => "https://www.startpage.com/sp/search?q=%s",
            Engine::Google => "https://www.google.com/search?q=%s",
            Engine::Bing => "https://www.bing.com/search?q=%s",
            Engine::Custom => "",
        }
    }
}

impl From<String> for Engine {
    /// Anything else in a hand-edited file means the default.
    fn from(name: String) -> Engine {
        Engine::named(&name).unwrap_or_default()
    }
}

impl From<Engine> for &'static str {
    fn from(e: Engine) -> &'static str {
        e.name()
    }
}

/// What a window searches with. One that hides your address always uses DuckDuckGo.
pub fn engine(st: &Settings, tor: bool) -> Engine {
    if tor {
        Engine::DuckDuckGo
    } else {
        st.search_engine
    }
}

/// The address that searches for `text`.
pub fn address(st: &Settings, tor: bool, text: &str) -> String {
    let template = match engine(st, tor) {
        Engine::Custom => &st.search_custom,
        e => e.template(),
    };
    template.replacen("%s", &encode(text.trim()), 1)
}

/// What the engine is called on the pages: its label, or the custom site's name.
pub fn shown(st: &Settings, tor: bool) -> String {
    match engine(st, tor) {
        Engine::Custom => {
            let site = site(&st.search_custom).to_lowercase();
            site.strip_prefix("www.").unwrap_or(&site).to_string()
        }
        e => e.label().to_string(),
    }
}

/// A custom address, tidied up, or what is wrong with it.
pub fn custom(address: &str) -> Result<String, &'static str> {
    const NOT_ONE: &str = "that isn't a web address";
    let address = address.trim();
    if !address.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) {
        return Err("the address has to start with https://");
    }
    if address.chars().any(|c| c.is_whitespace() || c.is_control()) || address.chars().count() > 1000 {
        return Err(NOT_ONE);
    }
    if address.matches("%s").count() != 1 {
        return Err("the address needs %s once, where the words go");
    }
    let site = site(address);
    if site.is_empty() || site.starts_with(':') || site.contains(['%', '@', '\\']) {
        return Err(NOT_ONE);
    }
    Ok(format!("https://{}", &address[8..]))
}

/// The site (and port) in an address that starts with https://.
fn site(address: &str) -> &str {
    let rest = address.get(8..).unwrap_or("");
    rest.split(['/', '?', '#']).next().unwrap_or("")
}

/// `text` as it can stand anywhere in an address.
pub fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "https://www.Example.com:8443/?q=%s";

    fn with(engine: Engine) -> Settings {
        Settings { search_engine: engine, search_custom: OWN.into(), ..Settings::default() }
    }

    #[test]
    fn every_engine_searches_for_exactly_what_you_typed() {
        let text = "a&b #1 100% c++ é オオカミ 🐺 %s";
        assert_eq!(
            address(&with(Engine::DuckDuckGo), false, &format!("  {text} ")),
            "https://duckduckgo.com/?q=a%26b%20%231%20100%25%20c%2B%2B%20%C3%A9%20%E3%82%AA%E3%82%AA%E3%82%AB%E3%83%9F%20%F0%9F%90%BA%20%25s"
        );
        for e in Engine::ALL {
            let url = address(&with(e), false, text);
            let (start, words) = url.split_once("q=").unwrap();
            assert_eq!(format!("{start}q=%s"), if e == Engine::Custom { OWN } else { e.template() });
            assert!(!words.contains(['&', '#', '+', ' ']), "{url}");
            assert_eq!(crate::percent_decode(words), text, "{url}");
        }
    }

    #[test]
    fn a_custom_address_needs_https_and_one_place_for_the_words() {
        for (given, want) in [
            ("https://a.test/find?q=%s&x=1", "https://a.test/find?q=%s&x=1"),
            ("https://a.test/find/%s", "https://a.test/find/%s"),
            ("https://a.test/#%s", "https://a.test/#%s"),
            ("https://a.test?%s", "https://a.test?%s"),
            ("https://a.test:8443/%s", "https://a.test:8443/%s"),
            ("https://[::1]:8443/%s", "https://[::1]:8443/%s"),
            ("https://オオカミ.test/%s", "https://オオカミ.test/%s"),
            ("  HTTPS://A.test/Find?q=%s\n", "https://A.test/Find?q=%s"),
        ] {
            assert_eq!(custom(given).as_deref(), Ok(want), "{given}");
        }
        for bad in ["", "a.test/%s", "http://a.test/%s", "javascript:alert('%s')", "file:///%s", "wolf://localhost/%s", "オオカミオオカミ"] {
            assert_eq!(custom(bad), Err("the address has to start with https://"), "{bad}");
        }
        for bad in ["https://a.test/", "https://a.test/%s/%s", "https://"] {
            assert_eq!(custom(bad), Err("the address needs %s once, where the words go"), "{bad}");
        }
        let long = format!("https://a.test/{}?q=%s", "x".repeat(1000));
        for bad in ["https://%s.test/", "https://me@a.test/%s", "https://a.test\\@b.test/%s", "https://a.test/a b/%s", "https://a.test/\u{7}%s", "https:///%s", "https://?%s", "https://:443/%s", &long] {
            assert_eq!(custom(bad), Err("that isn't a web address"), "{bad}");
        }
    }

    #[test]
    fn a_window_that_hides_your_address_keeps_duckduckgo() {
        for e in Engine::ALL {
            let st = with(e);
            assert_eq!(engine(&st, true), Engine::DuckDuckGo);
            assert_eq!(address(&st, true, "grey wolf"), "https://duckduckgo.com/?q=grey%20wolf");
            assert_eq!(shown(&st, true), "DuckDuckGo");
            assert_eq!(engine(&st, false), e);
        }
    }

    #[test]
    fn engines_have_a_name_in_the_file_and_one_on_the_pages() {
        for e in Engine::ALL {
            assert_eq!(Engine::named(e.name()), Some(e));
            assert_eq!(Engine::from(e.name().to_string()), e);
        }
        assert_eq!(Engine::from("nonsense".to_string()), Engine::DuckDuckGo);
        assert_eq!(shown(&with(Engine::Brave), false), "Brave Search");
        assert_eq!(shown(&with(Engine::Custom), false), "example.com:8443");
    }
}
