//! FOR TESTS ONLY (packaging/linux/smoke-passwords.py): WOLFLITE_TEST_SCRIPT=FOLDER lets a test do
//! what you would do in the toolbar and in WolfLite's own pages: it runs the scripts that are put
//! into that folder as NUMBER.chrome or NUMBER.tab, and writes what came of it to NUMBER.answer. (A
//! private window has its own folder in there, `private`.)
//! Never in a website, and only together with the other two settings for tests (port.rs). One
//! that is started so never opens the vault you use (passwords.rs).

use gtk::gio;
use webkit2gtk::WebViewExt;
use wry::WebViewExtUnix;

pub fn listen() {
    let Some(folder) = std::env::var_os("WOLFLITE_TEST_SCRIPT").map(std::path::PathBuf::from).filter(|_| crate::port::is_tested()) else { return };
    let folder = if wl_demo::is_private() { folder.join("private") } else { folder };
    eprintln!("WolfLite: FOR TESTS: it does what is in {}", folder.display());
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(40));
        for f in std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|f| f.path()) {
            let tab = match f.extension().and_then(|e| e.to_str()) {
                Some("chrome") => false,
                Some("tab") => true,
                _ => continue,
            };
            let Ok(js) = std::fs::read_to_string(&f) else { continue };
            let _ = std::fs::remove_file(&f);
            crate::passwords::on_ui(move |wins| {
                let Some(w) = wins.first() else { return };
                let Some(page) = (if tab { w.tabs.get(&w.state.active).map(|e| &e.webview) } else { Some(&w.chrome) }) else { return };
                let page = page.webview();
                let out = f.with_extension("answer");
                let say = move |text: String| {
                    let _ = std::fs::write(out.with_extension("new"), text).and_then(|()| std::fs::rename(out.with_extension("new"), &out));
                };
                if !crate::scheme_linux::shows_own(&page) {
                    return say("not one of WolfLite's own pages".into());
                }
                page.call_async_javascript_function(&js, None, None, None, gio::Cancellable::NONE, move |r| say(r.map_or_else(|e| format!("error: {e}"), |v| v.to_string())));
            });
        }
    });
}
