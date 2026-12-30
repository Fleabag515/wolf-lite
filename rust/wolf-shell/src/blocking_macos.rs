//! macOS: WebKit is given what to block as rules (wl_demo::blocking::webkit_rules), which it
//! compiles and then applies itself, before a request is made. (Linux: blocking_linux.rs.)

use std::cell::RefCell;

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2_foundation::{NSError, NSString, NSURL};
use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore, WKUserContentController};
use wry::WebViewExtMacOS;

thread_local! {
    /// The rules, once they are compiled.
    static RULES: RefCell<Option<Retained<WKContentRuleList>>> = const { RefCell::new(None) };
    /// Of the tabs that are open.
    static TABS: RefCell<Vec<Weak<WKUserContentController>>> = const { RefCell::new(Vec::new()) };
}

/// Compiles the rules, and has every tab use them once they are ready. To be called again when
/// the sites that are let off have changed.
pub fn set(rules: String) {
    let folder = wl_demo::data_dir().join("filters");
    let _ = std::fs::create_dir_all(&folder);
    let folder = unsafe { NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&folder.to_string_lossy()), true) };
    let Some(store) = (unsafe { WKContentRuleListStore::storeWithURL(Some(&folder)) }) else {
        eprintln!("WolfLite: ads are not blocked: no place for the rules");
        return;
    };
    let ready = RcBlock::new(|list: *mut WKContentRuleList, error: *mut NSError| {
        let Some(list) = (unsafe { Retained::retain(list) }) else {
            let why = unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or_default();
            eprintln!("WolfLite: ads are not blocked: {why}");
            return;
        };
        TABS.with_borrow_mut(|tabs| {
            tabs.retain(|t| {
                let Some(t) = t.load() else { return false };
                unsafe {
                    t.removeAllContentRuleLists();
                    t.addContentRuleList(&list);
                }
                true
            })
        });
        RULES.set(Some(list));
    });
    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(Some(&NSString::from_str("wolflite")), Some(&NSString::from_str(&rules)), Some(&ready));
    }
}

/// For a new tab.
pub fn install(webview: &wry::WebView) {
    add_to(&webview.manager());
}

/// For a page of its own.
pub fn add_to(pages: &Retained<WKUserContentController>) {
    RULES.with_borrow(|r| r.iter().for_each(|r| unsafe { pages.addContentRuleList(r) }));
    TABS.with_borrow_mut(|t| t.push(Weak::from_retained(pages)));
}
