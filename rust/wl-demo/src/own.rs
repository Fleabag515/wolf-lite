//! Where LiteWolf's own pages come from, if not from a port: `wolf://localhost/start` and so on
//! are answered by the shell in its own process (scheme_linux.rs there), so that no other
//! program, and no website, has anything to connect to.
//!
//! No website gets anything done there either. The web engine keeps them away from the scheme;
//! and should one slip through, a request does something only if it comes from a tab that shows
//! one of these pages (the shell sees to that) and brings the key that is written into them.

use crate::load_json;

pub const SCHEME: &str = "wolf";
/// What the address of each of them starts with, before the '/'.
pub const BASE: &str = "wolf://localhost";
/// The header in which they send [`key`]. (See assets/api.js.)
pub const KEY_HEADER: &str = "x-wolf-key";

/// All of them. (The same list as in assets/api.js.)
const PAGES: [&str; 8] = ["/start", "/history", "/settings", "/about", "/import", "/bookmarks", "/addons", "/passwords"];

/// The path of one of these pages (never of an /api/ route).
pub fn path(url: &str) -> Option<&str> {
    let path = url.strip_prefix(BASE)?.split(['?', '#']).next()?;
    (path.starts_with('/') && !path.starts_with("/api/")).then_some(path)
}

/// What only these pages know. New with every start.
pub fn key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(crate::random_name)
}

/// Is this [`key`]?
pub fn is_key(text: &str) -> bool {
    crate::ct_eq(text.as_bytes(), key().as_bytes())
}

/// The page, with the key in it for api.js.
pub(crate) fn with_key(html: &str) -> String {
    html.replacen(r#"<script src="/api.js""#, &format!(r#"<script src="/api.js" data-key="{}""#, key()), 1)
}

/// The ports that they came from before: those LiteWolf tried, and the one it wrote down.
fn old_ports() -> Vec<u16> {
    let written_down: u16 = load_json(&crate::data_dir().join("port.json"));
    [8090, 18090, 28090, 18091, 28091].into_iter().chain(Some(written_down).filter(|p| *p != 0)).collect()
}

/// `http://127.0.0.1:8090/settings#x` was one of them: "/settings#x". Another program may have
/// had one of the ports, so only what LiteWolf had a page for counts.
///
/// Only for what an earlier version saved: today any program can be at such an address.
pub(crate) fn old_page<'a>(url: &'a str, ports: &[u16]) -> Option<&'a str> {
    let (port, _) = url.strip_prefix("http://127.0.0.1:")?.split_once('/')?;
    let rest = &url["http://127.0.0.1:".len() + port.len()..];
    let known = ports.iter().any(|p| p.to_string() == port) && PAGES.contains(&rest.split(['?', '#']).next()?);
    known.then_some(rest)
}

/// There once what an earlier version saved has been gone through. (Then it stays.)
pub(crate) fn moved() -> std::path::PathBuf {
    crate::data_dir().join("own-pages-moved")
}

/// At the first start with a scheme: the bookmarks of these pages get their new addresses, and
/// they are taken out of the history, where they once were. Never again after that: LiteWolf has
/// left the ports, so a page there that you bookmark or visit now is another program's.
pub(crate) fn move_saved(bookmarks: &mut crate::bookmarks::Bookmarks) {
    if crate::is_private() || moved().exists() {
        return;
    }
    let ports = old_ports();
    let done = bookmarks.renew(&ports).and_then(|()| crate::HistoryFiles::leave_out(&ports));
    if let Err(e) = done.and_then(|()| crate::write_atomic(&moved(), b"1").map_err(|e| e.to_string())) {
        eprintln!("LiteWolf: old addresses of its own pages stay until the next start: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_its_own_pages_are_taken_for_them() {
        assert_eq!(path("wolf://localhost/settings?a#b"), Some("/settings"));
        for no in ["wolf://localhost/api/history", "wolf://localhost", "wolf://localhost.evil.test/start", "wolf://localhost@evil.test/start", "wolf://LOCALHOST/start", "https://localhost/start", "wolf:start"] {
            assert_eq!(path(no), None, "{no}");
        }
    }

    #[test]
    fn the_pages_themselves_know_the_same_list() {
        let list = format!("const PAGES = ['{}'];", PAGES.join("', '"));
        assert!(include_str!("../assets/api.js").contains(&list), "{list}");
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
    }

    #[test]
    fn what_an_earlier_version_saved_is_moved_once() {
        use crate::{bookmarks::Bookmarks, HistoryFiles};
        let _turn = crate::tabs::tests::turn();
        HistoryFiles::forget();
        let (marks, port) = (crate::data_dir().join("bookmarks.json"), crate::data_dir().join("port.json"));
        let _ = std::fs::remove_file(moved());
        let old = r#"[{"title":"S","url":"http://127.0.0.1:8090/settings#dim","ts":5},{"title":"f","items":[{"title":"H","url":"http://127.0.0.1:40123/history"},{"title":"other","url":"http://127.0.0.1:8090/ui"}]}]"#;
        let visits = r#"[{"title":"S","url":"http://127.0.0.1:8090/settings","ts":2},{"title":"a","url":"https://a.test/","ts":1}]"#;
        std::fs::write(&port, "40123").unwrap();
        std::fs::write(&marks, old).unwrap();
        for f in [HistoryFiles::visits(), HistoryFiles::imported()] {
            std::fs::write(f, visits).unwrap();
        }
        // As at a start: read, and moved if that has not been done.
        let start = || {
            let mut b = Bookmarks::load(true);
            move_saved(&mut b);
            b
        };
        let urls = |b: &Bookmarks| b.all().iter().map(|b| b.url.clone()).collect::<Vec<_>>();
        let visited = || HistoryFiles::load(true, "-").len();

        let mut b = start();
        let new = ["wolf://localhost/settings#dim", "wolf://localhost/history", "http://127.0.0.1:8090/ui"];
        assert_eq!(urls(&b), new);
        assert_eq!((urls(&Bookmarks::load(true)), visited()), (new.map(String::from).to_vec(), 1), "in the files too");

        // From now on, this is another program's.
        let theirs = "http://127.0.0.1:8090/about";
        b.add("Mine", theirs, 0).unwrap();
        std::fs::write(HistoryFiles::visits(), visits).unwrap();
        let mut b = start();
        assert_eq!((urls(&b)[0].as_str(), visited()), (theirs, 2));
        b.add("one more", "https://b.test/", 0).unwrap();
        assert_eq!(urls(&start())[1], theirs);

        // If it can't be saved, the next start does it.
        std::fs::remove_file(moved()).unwrap();
        std::fs::remove_file(&marks).unwrap();
        std::fs::create_dir_all(marks.join("x")).unwrap();
        start();
        assert!(!moved().exists());
        std::fs::remove_dir_all(&marks).unwrap();
        crate::blocked_files().lock().unwrap().remove(&marks); // (a new process knows nothing of that)
        start();
        assert!(moved().exists() && !marks.exists(), "a new data folder has nothing to move, and that is settled");
        let _ = std::fs::remove_file(port);
        HistoryFiles::forget();
    }
}
