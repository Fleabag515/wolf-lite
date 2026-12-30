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

/// In a window behind Tor: looking up names ahead of time wouldn't ask Tor.
pub fn ask_only_tor(webview: &wry::WebView) {
    if let Some(s) = WebViewExt::settings(&webview.webview()) {
        s.set_enable_dns_prefetching(false);
    }
}

/// For a new tab.
pub fn install(webview: &wry::WebView) {
    if wl_demo::tor::port().is_some() {
        ask_only_tor(webview);
    }
    let Some(manager) = webview.webview().user_content_manager() else { return };
    add(&manager);
    TABS.with(|t| t.borrow_mut().push(manager.downgrade()));
}
