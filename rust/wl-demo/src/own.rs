//! Where WolfLite's own pages come from, if not from a port: `wolf://localhost/start` and so on
//! are answered by the shell in its own process (scheme_linux.rs there), so that no other
//! program, and no website, has anything to connect to.
//!
//! No website gets anything done there either. The web engine keeps them away from the scheme;
//! and should one slip through, a request does something only if it comes from a tab that shows
//! one of these pages (the shell sees to that) and brings the key that is written into them.

use crate::load_json;

/// SCRATCH ONLY: break one rule, to see its check go red.
pub fn broken(n: &str) -> bool { std::env::var("BREAK").is_ok_and(|v| v == n) }
pub const SCHEME: &str = "wolf";
/// What the address of each of them starts with, before the '/'.
pub const BASE: &str = "wolf://localhost";
/// The header in which they send [`key`]. (See assets/api.js.)
pub const KEY_HEADER: &str = "x-wolf-key";

/// The path of one of these pages (never of an /api/ route).
pub fn path(url: &str) -> Option<&str> {
    let path = url.strip_prefix(BASE)?.split(['?', '#']).next()?;
    (path.starts_with('/') && !path.starts_with("/api/")).then_some(path)
}

/// What only these pages know. New with every start.
pub fn key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| for_tests().unwrap_or_else(crate::random_name))
}

/// Windows, for tests only: a script that drives a copy of WolfLite over its port chooses the
/// key. Never by accident: it takes a data folder of that copy's own, too.
fn for_tests() -> Option<String> {
    let set = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let key = set("WOLFLITE_TEST_KEY").filter(|_| cfg!(windows))?;
    set("WOLFLITE_DATA_DIR").map(|_| key)
}

/// Windows: a private window that is opened by a WolfLite without a channel (see wl_channel) gets
/// the keys for its port in these: to tell it about a bookmark, and to have it close.
pub const OPENER: &str = "WOLFLITE_OPENER_KEY";
pub const REPLACED: &str = "WOLFLITE_REPLACED_KEY";
static THEIRS: std::sync::OnceLock<[Option<String>; 2]> = std::sync::OnceLock::new();

/// Reads those, and takes them out of the environment. To be called before there is any thread.
pub fn take_keys() {
    let _ = THEIRS.set([OPENER, REPLACED].map(|name| {
        let key = std::env::var(name).ok().filter(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric()));
        std::env::remove_var(name);
        key
    }));
}
/// The one that was in `name`.
pub fn key_of(name: &str) -> Option<&'static str> {
    if broken("their-key") { return None; }
    THEIRS.get()?[(name != OPENER) as usize].as_deref()
}

static KEY_ON_PORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Windows and macOS: the pages come from a port, but what they ask for there has to bring the
/// key all the same.
///
/// Windows: an add-on in a normal window can open a private window's port in a tab and use the
/// page there, which then asks as one of WolfLite's own. So the key is in no answer at all: the
/// shell gives it only to the pages of its own port (`key_for_own_pages` there), from which the
/// engine keeps its add-ons away.
///
/// macOS (which has no add-ons): WebKit does not say of every request which site it comes from,
/// so its silence can't be taken for a yes (see `gate`). There it is written into the pages. A
/// website can't read it: it is in no answer that it is let see.
pub fn ask_for_key_on_port() {
    KEY_ON_PORT.store(true, std::sync::atomic::Ordering::Relaxed);
}
pub(crate) fn key_on_port() -> bool {
    KEY_ON_PORT.load(std::sync::atomic::Ordering::Relaxed)
}

/// The page, with the key in it for api.js.
pub(crate) fn with_key(html: &str) -> String {
    html.replacen(r#"<script src="/api.js""#, &format!(r#"<script src="/api.js" data-key="{}""#, key()), 1)
}

/// The ports that they came from before: those WolfLite tried, and the one it wrote down.
pub(crate) fn old_ports() -> Vec<u16> {
    let written_down: u16 = load_json(&crate::data_dir().join("port.json"));
    [8090, 18090, 28090, 18091, 28091].into_iter().chain(Some(written_down).filter(|p| *p != 0)).collect()
}

/// `http://127.0.0.1:8090/settings#x` was one of them: "/settings#x". Another program may have
/// had one of the ports, so only what WolfLite had a page for counts.
pub(crate) fn old_page<'a>(url: &'a str, ports: &[u16]) -> Option<&'a str> {
    const PAGES: [&str; 7] = ["/start", "/history", "/settings", "/about", "/import", "/bookmarks", "/addons"];
    let (port, _) = url.strip_prefix("http://127.0.0.1:")?.split_once('/')?;
    let rest = &url["http://127.0.0.1:".len() + port.len()..];
    let known = ports.iter().any(|p| p.to_string() == port) && PAGES.contains(&rest.split(['?', '#']).next()?);
    known.then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_of_other_windows_are_taken_out_of_the_environment() {
        std::env::set_var(OPENER, "abc123");
        std::env::set_var(REPLACED, "a\r\nb: c");
        take_keys();
        assert_eq!((key_of(OPENER), key_of(REPLACED)), (Some("abc123"), None), "and only what can be a key");
        assert!(std::env::var_os(OPENER).is_none() && std::env::var_os(REPLACED).is_none());
    }

    #[test]
    fn only_its_own_pages_are_taken_for_them() {
        assert_eq!(path("wolf://localhost/settings?a#b"), Some("/settings"));
        for no in ["wolf://localhost/api/history", "wolf://localhost", "wolf://localhost.evil.test/start", "wolf://localhost@evil.test/start", "wolf://LOCALHOST/start", "https://localhost/start", "wolf:start"] {
            assert_eq!(path(no), None, "{no}");
        }
    }

    #[test]
    fn a_page_from_the_port_is_known_by_its_port_and_its_name() {
        let ports = [8090, 40123];
        assert_eq!(old_page("http://127.0.0.1:8090/settings", &ports), Some("/settings"));
        assert_eq!(old_page("http://127.0.0.1:40123/addons?add=x#y", &ports), Some("/addons?add=x#y"));
        for no in [
            "http://127.0.0.1:8090/", "http://127.0.0.1:8090/upstream", "http://127.0.0.1:8090/settings/x", "http://127.0.0.1:8091/settings", "http://127.0.0.1:/settings",
            "http://127.0.0.1:08090/settings", "https://127.0.0.1:8090/settings", "http://127.0.0.1:8090@evil.test/settings", "http://127.0.0.1/settings", "http://localhost:8090/settings",
        ] {
            assert_eq!(old_page(no, &ports), None, "{no}");
        }
        assert_eq!(old_page("http://127.0.0.1:8090/settings", &[]), None, "still in use where there is a port");
    }
}
