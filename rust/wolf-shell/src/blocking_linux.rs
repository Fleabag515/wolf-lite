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
    let folder = folder.join("filters");
    let _ = std::fs::create_dir_all(&folder);
    let Ok(folder) = CString::new(folder.to_string_lossy().into_owned()) else { return };
    let rules = glib::Bytes::from_owned(rules.into_bytes());
    unsafe {
        // (the store is let go of in `ready`)
        let store = webkit::webkit_user_content_filter_store_new(folder.as_ptr());
        webkit::webkit_user_content_filter_store_save(store, c"wolflite".as_ptr(), rules.to_glib_none().0, null_mut(), Some(ready), null_mut());
    }
}

unsafe extern "C" fn ready(store: *mut glib::gobject_ffi::GObject, result: *mut gio::ffi::GAsyncResult, _: gpointer) {
    let mut error = null_mut();
    let filter = webkit::webkit_user_content_filter_store_save_finish(store.cast(), result, &mut error);
    glib::gobject_ffi::g_object_unref(store);
    if filter.is_null() {
        let e: glib::Error = from_glib_full(error);
        eprintln!("WolfLite: ads are not blocked: {e}");
        return;
    }
    let old = FILTER.with(|f| f.replace(filter));
    TABS.with(|t| {
        t.borrow_mut().retain(|m| {
            let Some(m) = m.upgrade() else { return false };
            webkit::webkit_user_content_manager_remove_all_filters(m.to_glib_none().0);
            add(&m);
            true
        });
    });
    if !old.is_null() {
        webkit::webkit_user_content_filter_unref(old);
    }
}

/// `<link rel=dns-prefetch>` has the system look up a name, whatever proxy there is: a website
/// could tell by it whose name server you use. WebKit from 2.42 on has a switch of its own for
/// that, among its "features", and there the older one does nothing. (They are looked up while
/// WolfLite runs, so that it still starts with an older WebKit. A window that a website opens
/// has the settings of the tab it comes from.)
fn no_dns_prefetching(settings: &webkit2gtk::Settings) {
    use std::ffi::{c_char, c_void, CStr};
    type Pointer = *mut c_void;
    extern "C" {
        fn dlsym(library: Pointer, name: *const c_char) -> Pointer;
    }
    settings.set_enable_dns_prefetching(false);
    let find = |name: &CStr| Some(unsafe { dlsym(null_mut(), name.as_ptr()) }).filter(|f| !f.is_null());
    let all = (|| Some((
        find(c"webkit_settings_get_all_features")?, find(c"webkit_feature_list_get_length")?, find(c"webkit_feature_list_get")?,
        find(c"webkit_feature_list_unref")?, find(c"webkit_feature_get_identifier")?, find(c"webkit_settings_set_feature_enabled")?,
    )))();
    let Some((list, length, get, unref, name, set)) = all else { return };
    let mut done = false;
    // (as they are declared in WebKitSettings.h and WebKitFeature.h)
    unsafe {
        let list = std::mem::transmute::<Pointer, extern "C" fn() -> Pointer>(list)();
        let length = std::mem::transmute::<Pointer, extern "C" fn(Pointer) -> usize>(length)(list);
        let get: extern "C" fn(Pointer, usize) -> Pointer = std::mem::transmute(get);
        let name: extern "C" fn(Pointer) -> *const c_char = std::mem::transmute(name);
        let set: extern "C" fn(*mut webkit::WebKitSettings, Pointer, glib::ffi::gboolean) = std::mem::transmute(set);
        for feature in (0..length).map(|i| get(list, i)) {
            if CStr::from_ptr(name(feature)).to_bytes().starts_with(b"LinkDNSPrefetch") {
                set(settings.to_glib_none().0, feature, 0);
                done = true;
            }
        }
        std::mem::transmute::<Pointer, extern "C" fn(Pointer)>(unref)(list);
    }
    if !done {
        eprintln!("WolfLite: this WebKit has no switch for looking up names ahead of time");
    }
}

/// For a new tab.
pub fn install(webview: &wry::WebView) {
    if let (Some(s), true) = (WebViewExt::settings(&webview.webview()), wl_demo::tor::port().is_some()) {
        no_dns_prefetching(&s);
    }
    let Some(manager) = webview.webview().user_content_manager() else { return };
    add(&manager);
    TABS.with(|t| t.borrow_mut().push(manager.downgrade()));
}
