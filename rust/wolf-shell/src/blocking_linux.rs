//! Linux: WebKit is given what to block as rules (wl_demo::blocking::webkit_rules), which it
//! compiles and then applies itself, before a request is made. (The webkit2gtk crate leaves
//! this part of WebKit out, so it is called directly.)

use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::ptr::null_mut;

use gtk::glib::{self, ffi::gpointer, translate::*};
use gtk::{gio, prelude::*};
use webkit2gtk::{NetworkProxyMode, NetworkProxySettings, SettingsExt, UserContentManager, WebViewExt, WebsiteDataManagerExt};
use webkit2gtk_sys as webkit;
use wry::WebViewExtUnix;

thread_local! {
    /// The rules, once they are compiled. (Kept until WolfLite ends.)
    static FILTER: Cell<*mut webkit::WebKitUserContentFilter> = const { Cell::new(null_mut()) };
    /// For HTTPS first: has the page itself, not the frames in it, go to https instead of http.
    static HTTP_FILTER: Cell<*mut webkit::WebKitUserContentFilter> = const { Cell::new(null_mut()) };
    /// The folder made for it, if it was one of its own.
    static IN_MEMORY: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
    /// Of the tabs that are open.
    static TABS: RefCell<Vec<glib::WeakRef<UserContentManager>>> = const { RefCell::new(Vec::new()) };
}

/// Everything goes to Tor, which also looks up the names of sites. (WolfLite's own pages don't
/// come over the network: see scheme_linux.rs.)
/// To be called before the first tab is made.
pub fn go_through(toolbar: &wry::WebView, tor: u16) {
    let data = toolbar.webview().website_data_manager().expect("no way to set a proxy");
    let mut proxy = NetworkProxySettings::new(Some(&format!("socks5://127.0.0.1:{tor}")), &[]);
    data.set_network_proxy_settings(NetworkProxyMode::Custom, Some(&mut proxy));
}

fn add(manager: &UserContentManager) {
    let filter = FILTER.with(Cell::get);
    if !filter.is_null() {
        unsafe { webkit::webkit_user_content_manager_add_filter(manager.to_glib_none().0, filter) };
    }
}

/// Compiles the rules (into `folder`), and has every tab use them once they are ready. To be
/// called again when the sites that are let off have changed.
pub fn set(folder: &std::path::Path, rules: String) {
    compile(folder, c"wolflite", rules, ready);
}

/// The same for the one that [`upgrade`] switches. Once, at the start. `elsewhere`: that folder
/// is on the disk, where a private window writes nothing new. Then it is one in memory, which is
/// gone as soon as the rules are read. (If there is no such thing: see tab_events_linux.rs, which
/// looks at the answer.)
pub fn set_http(folder: &std::path::Path, elsewhere: bool) {
    let mut folder = folder.to_path_buf();
    if elsewhere {
        use std::os::unix::fs::DirBuilderExt;
        folder = std::path::Path::new("/dev/shm").join(format!("wolflite-{}", wl_demo::random_name()));
        if let Err(e) = std::fs::DirBuilder::new().mode(0o700).create(&folder) {
            eprintln!("{NO_HTTPS}: {e}");
            return;
        }
        IN_MEMORY.with(|f| f.replace(Some(folder.clone())));
    }
    compile(&folder, c"wolflite-https", wl_demo::https_first::webkit_rules(), http_ready);
}

const NO_HTTPS: &str = "WolfLite: secure connections are only tried once a site has answered without";

type Ready = unsafe extern "C" fn(*mut glib::gobject_ffi::GObject, *mut gio::ffi::GAsyncResult, gpointer);

fn compile(folder: &std::path::Path, name: &std::ffi::CStr, rules: String, ready: Ready) {
    let folder = folder.join("filters");
    let _ = std::fs::create_dir_all(&folder);
    let Ok(folder) = CString::new(folder.to_string_lossy().into_owned()) else { return };
    let rules = glib::Bytes::from_owned(rules.into_bytes());
    unsafe {
        // (the store is let go of in `compiled`)
        let store = webkit::webkit_user_content_filter_store_new(folder.as_ptr());
        webkit::webkit_user_content_filter_store_save(store, name.as_ptr(), rules.to_glib_none().0, null_mut(), Some(ready), null_mut());
    }
}

unsafe fn compiled(store: *mut glib::gobject_ffi::GObject, result: *mut gio::ffi::GAsyncResult, without: &str) -> *mut webkit::WebKitUserContentFilter {
    let mut error = null_mut();
    let filter = webkit::webkit_user_content_filter_store_save_finish(store.cast(), result, &mut error);
    glib::gobject_ffi::g_object_unref(store);
    if filter.is_null() {
        let e: glib::Error = from_glib_full(error);
        eprintln!("{without}: {e}");
    }
    filter
}

/// (Not given to the tabs here: each gets it when it is about to go to an http address. Given
/// to one that is on its way to one already, it could change what may stay as it is.)
unsafe extern "C" fn http_ready(store: *mut glib::gobject_ffi::GObject, result: *mut gio::ffi::GAsyncResult, _: gpointer) {
    let filter = compiled(store, result, NO_HTTPS);
    HTTP_FILTER.with(|f| f.set(filter));
    if let Some(folder) = IN_MEMORY.with(|f| f.take()) {
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// The page is about to go to an http address: is WebKit to take https instead? It then does so
/// before anything is sent, on a redirect too, and it stays the page's own navigation: the
/// website gets no script of WolfLite's to see, no cookies or referrer it wouldn't have got, and
/// the history is as it would have been. This is for the whole tab, so a frame that goes
/// somewhere at the same moment may switch it back: tab_events_linux.rs looks at the answer too.
pub fn upgrade(page: &webkit2gtk::WebView, on: bool) {
    let filter = HTTP_FILTER.with(Cell::get);
    let Some(manager) = page.user_content_manager().filter(|_| !filter.is_null()) else { return };
    unsafe {
        webkit::webkit_user_content_manager_remove_filter(manager.to_glib_none().0, filter);
        if on {
            webkit::webkit_user_content_manager_add_filter(manager.to_glib_none().0, filter);
        }
    }
}

unsafe extern "C" fn ready(store: *mut glib::gobject_ffi::GObject, result: *mut gio::ffi::GAsyncResult, _: gpointer) {
    let filter = compiled(store, result, "WolfLite: ads are not blocked");
    if filter.is_null() {
        return;
    }
    let old = FILTER.with(|f| f.replace(filter));
    TABS.with(|t| {
        t.borrow_mut().retain(|m| {
            let Some(m) = m.upgrade() else { return false };
            if !old.is_null() {
                webkit::webkit_user_content_manager_remove_filter(m.to_glib_none().0, old);
            }
            add(&m);
            true
        });
    });
    if !old.is_null() {
        webkit::webkit_user_content_filter_unref(old);
    }
}

/// For a new tab.
pub fn install(webview: &wry::WebView) {
    if let (Some(s), true) = (WebViewExt::settings(&webview.webview()), wl_demo::tor::port().is_some()) {
        s.set_enable_dns_prefetching(false); // (it wouldn't ask Tor)
    }
    let Some(manager) = webview.webview().user_content_manager() else { return };
    add(&manager);
    TABS.with(|t| t.borrow_mut().push(manager.downgrade()));
}
