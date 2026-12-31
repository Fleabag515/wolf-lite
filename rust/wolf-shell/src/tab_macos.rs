//! macOS: what wry leaves out about the page in a tab (on Windows in tab_events.rs, on Linux in
//! tab_events_linux.rs): links that open a new tab, windows and redirects nobody asked for,
//! a page's questions, what it may use, what is seen if it can't be loaded, and downloads.
//!
//! WebKit asks one object about all of this, its delegate. wry has one of its own, which knows
//! less: [`Delegate`] takes its place and passes on to it what it needs to hear.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::Block;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, Bool, NSObject, ProtocolObject};
use objc2::{declare_class, msg_send, msg_send_id, mutability::MainThreadOnly, sel, ClassType, DeclaredClass};
use objc2_app_kit::{NSBackingStoreType, NSEventModifierFlags, NSWindow, NSWindowDelegate, NSWindowStyleMask};
use objc2_foundation::{MainThreadMarker, NSArray, NSError, NSNotification, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURLRequest, NSURL};
use objc2_web_kit::*;
use wry::WebViewExtMacOS;

use crate::popup_guard::Guard;

/// So long a page is left alone after you had it stop asking, whatever it goes to.
const QUIET: Duration = Duration::from_secs(10);

pub struct Tab {
    pub guard: Rc<Guard>,
    /// A message from a page, and the origin of that page.
    pub hear: Box<dyn Fn(&str, String)>,
    pub open_tab: Box<dyn Fn(String)>,
    /// The page changed its own address (`visit` as in [`crate::address_change`]).
    pub moved: Box<dyn Fn(&str, bool)>,
    /// May the page go there?
    pub allowed: Box<dyn Fn(String) -> bool>,
}

pub struct Ivars {
    /// None: the toolbar, which goes nowhere and opens nothing.
    tab: Option<Rc<Tab>>,
    /// wry's own. (It holds on to the webview, which holds on to this.)
    wry: Option<(Weak<NSObject>, Weak<NSObject>)>,
    /// The address of the page that is there.
    shown: RefCell<String>,
    /// Another one is on its way.
    under_way: Cell<bool>,
    /// The small window that this page has to itself.
    window: Option<Retained<NSWindow>>,
    asked: Rc<Asked>,
}

/// What the page asked you (alert, confirm, prompt).
#[derive(Default)]
struct Asked {
    /// It did, and when that was last answered.
    before: Cell<bool>,
    last: Cell<Option<Instant>>,
    /// It is not to ask any more, and since when.
    stop: Cell<bool>,
    stopped: Cell<Option<Instant>>,
}

declare_class!(
    pub struct Delegate;

    unsafe impl ClassType for Delegate {
        type Super = NSObject;
        type Mutability = MainThreadOnly;
        const NAME: &'static str = "WolfLiteTabDelegate";
    }

    impl DeclaredClass for Delegate {
        type Ivars = Ivars;
    }

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl WKScriptMessageHandler for Delegate {
        #[method(userContentController:didReceiveScriptMessage:)]
        fn message(&self, _: &WKUserContentController, m: &WKScriptMessage) {
            let (Some(tab), body) = (&self.ivars().tab, unsafe { m.body() }) else { return };
            let is_text: bool = unsafe { msg_send![&*body, isKindOfClass: NSString::class()] };
            if is_text {
                let text = unsafe { Retained::cast::<NSString>(body) }.to_string();
                (tab.hear)(&text, origin(&*unsafe { m.frameInfo() }));
            }
        }
    }

    unsafe impl WKNavigationDelegate for Delegate {
        #[method(webView:decidePolicyForNavigationAction:decisionHandler:)]
        fn may_go(&self, _: &WKWebView, action: &WKNavigationAction, answer: &Block<dyn Fn(WKNavigationActionPolicy)>) {
            answer.call((self.policy(action),));
        }

        #[method(webView:decidePolicyForNavigationResponse:decisionHandler:)]
        fn may_show(&self, _: &WKWebView, r: &WKNavigationResponse, answer: &Block<dyn Fn(WKNavigationResponsePolicy)>) {
            let to_keep = unsafe { !r.canShowMIMEType() || is_attachment(&r.response()) };
            answer.call((match (to_keep, &self.ivars().wry) {
                (false, _) => WKNavigationResponsePolicy::Allow,
                (true, Some(_)) => WKNavigationResponsePolicy::Download,
                (true, None) => WKNavigationResponsePolicy::Cancel,
            },));
        }

        #[method(webView:didStartProvisionalNavigation:)]
        fn started(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            self.ivars().under_way.set(true);
        }

        #[method(webView:didCommitNavigation:)]
        fn there(&self, page: &WKWebView, n: Option<&WKNavigation>) {
            let i = self.ivars();
            i.under_way.set(false);
            i.shown.replace(address(page));
            i.asked.before.set(false);
            i.asked.stop.set(false);
            if let Some(w) = &i.window {
                w.setTitle(&NSString::from_str(&site(&address(page))));
            }
            if let Some(wry) = self.wry() {
                let _: () = unsafe { msg_send![&*wry, webView: page, didCommitNavigation: n] };
            }
        }

        #[method(webView:didFinishNavigation:)]
        fn loaded(&self, page: &WKWebView, n: Option<&WKNavigation>) {
            if let Some(wry) = self.wry() {
                let _: () = unsafe { msg_send![&*wry, webView: page, didFinishNavigation: n] };
            }
        }

        #[method(webView:didFailProvisionalNavigation:withError:)]
        fn failed(&self, page: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            self.ivars().under_way.set(false);
            self.say_why(page, error);
        }

        #[method(webView:navigationAction:didBecomeDownload:)]
        fn link_is_download(&self, page: &WKWebView, action: &WKNavigationAction, d: &WKDownload) {
            if let Some(wry) = self.wry() {
                let _: () = unsafe { msg_send![&*wry, webView: page, navigationAction: action, didBecomeDownload: d] };
            }
        }

        #[method(webView:navigationResponse:didBecomeDownload:)]
        fn answer_is_download(&self, page: &WKWebView, r: &WKNavigationResponse, d: &WKDownload) {
            self.ivars().under_way.set(false);
            if let Some(wry) = self.wry() {
                let _: () = unsafe { msg_send![&*wry, webView: page, navigationResponse: r, didBecomeDownload: d] };
            }
        }
    }

    unsafe impl WKUIDelegate for Delegate {
        // A link's new window is a tab. One that a script opens with a size is a small window of
        // its own, such as those for signing in, which talk to the page they came from.
        #[method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:)]
        fn new_window(&self, _: &WKWebView, how: &WKWebViewConfiguration, action: &WKNavigationAction, looks: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
            self.window_for(how, action, looks)
        }

        #[method(webViewDidClose:)]
        fn closed(&self, _: &WKWebView) {
            if let Some(w) = &self.ivars().window {
                w.close();
            }
        }

        #[method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:)]
        fn alert(&self, page: &WKWebView, text: &NSString, from: &WKFrameInfo, done: &Block<dyn Fn()>) {
            let done = done.copy();
            self.ask(page, from, text, None, false, move |_, _| done.call(()));
        }

        #[method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:)]
        fn confirm(&self, page: &WKWebView, text: &NSString, from: &WKFrameInfo, done: &Block<dyn Fn(Bool)>) {
            let done = done.copy();
            self.ask(page, from, text, None, true, move |yes, _| done.call((Bool::new(yes),)));
        }

        #[method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:)]
        fn prompt(&self, page: &WKWebView, text: &NSString, usual: Option<&NSString>, from: &WKFrameInfo, done: &Block<dyn Fn(*mut NSString)>) {
            let done = done.copy();
            self.ask(page, from, text, Some(usual.map(|t| t.to_string()).unwrap_or_default()), true, move |yes, typed| {
                let typed = NSString::from_str(&typed);
                done.call((if yes { Retained::as_ptr(&typed).cast_mut() } else { std::ptr::null_mut() },));
            });
        }

        #[method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:)]
        fn choose_files(&self, page: &WKWebView, what: &WKOpenPanelParameters, from: &WKFrameInfo, done: &Block<dyn Fn(*mut NSArray<NSURL>)>) {
            match self.ivars().wry.as_ref().and_then(|(_, ui)| ui.load()) {
                Some(wry) => unsafe { msg_send![&*wry, webView: page, runOpenPanelWithParameters: what, initiatedByFrame: from, completionHandler: done] },
                None => done.call((std::ptr::null_mut(),)),
            }
        }

        // You are asked, for each site. (wry says yes to every one of them.)
        #[method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:)]
        fn camera(&self, _: &WKWebView, _: &WKSecurityOrigin, _: &WKFrameInfo, _: WKMediaCaptureType, answer: &Block<dyn Fn(WKPermissionDecision)>) {
            answer.call((WKPermissionDecision::Prompt,));
        }
    }

    unsafe impl NSWindowDelegate for Delegate {
        #[method(windowWillClose:)]
        fn window_closes(&self, _: &NSNotification) {
            let gone = SMALL.with_borrow_mut(|s| s.iter().position(|d| std::ptr::eq(&**d, self)).map(|i| s.remove(i)));
            // (not at once: it is what this runs in)
            gone.map(Retained::autorelease_ptr);
        }
    }
);

thread_local! {
    /// Those of the small windows that are open.
    static SMALL: RefCell<Vec<Retained<Delegate>>> = const { RefCell::new(Vec::new()) };
}

impl Delegate {
    fn new(mtm: MainThreadMarker, tab: Option<Rc<Tab>>, wry: Option<(Weak<NSObject>, Weak<NSObject>)>, window: Option<Retained<NSWindow>>) -> Retained<Self> {
        let this = mtm.alloc::<Delegate>().set_ivars(Ivars { tab, wry, shown: RefCell::default(), under_way: Cell::new(false), window, asked: Rc::default() });
        unsafe { msg_send_id![super(this), init] }
    }

    fn wry(&self) -> Option<Retained<NSObject>> {
        self.ivars().wry.as_ref()?.0.load()
    }

    /// Asks you what the page wants to know, unless it is in the background or was told to stop.
    /// From the second time on you can have it stop: it could keep you from closing it, else.
    fn ask(&self, page: &WKWebView, from: &WKFrameInfo, text: &NSString, field: Option<String>, can_refuse: bool, done: impl Fn(bool, String) + 'static) {
        let asked = self.ivars().asked.clone();
        let lately = |t: &Cell<Option<Instant>>| t.get().is_some_and(|t| t.elapsed() < QUIET);
        if asked.stop.get() || lately(&asked.stopped) || unsafe { page.isHiddenOrHasHiddenAncestor() } {
            return done(false, String::new());
        }
        // (A page that asks and then loads itself again is asking again, too.)
        let ours = self.ivars().tab.is_none() || crate::own_page(&self.ivars().shown.borrow()).is_some();
        let can_stop = !ours && (asked.before.replace(true) || lately(&asked.last));
        crate::app_macos::ask(page, &says(from), &text.to_string(), field, can_refuse, can_stop, move |yes, typed, stop| {
            asked.last.set(Some(Instant::now()));
            if stop {
                asked.stop.set(true);
                asked.stopped.set(Some(Instant::now()));
            }
            done(yes, typed);
        });
    }

    fn window_for(&self, how: &WKWebViewConfiguration, action: &WKNavigationAction, looks: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
        let tab = self.ivars().tab.as_ref()?;
        let (to, link) = (asked_for(action), unsafe { action.navigationType() } == WKNavigationType::LinkActivated);
        let size = unsafe { (looks.width().map(|n| n.as_f64()), looks.height().map(|n| n.as_f64())) };
        // (Without an address a script fills it, which it can't do in a tab.)
        let small = !link && (size != (None, None) || matches!(&*to, "" | "about:blank"));
        // (WebKit only asks if there was a click, but takes WolfLite's own scripts for one.)
        if !tab.guard.may_open(&self.ivars().shown.borrow(), &to, link || !tab.guard.only_ours(), small) {
            return None;
        }
        if small {
            return small_window(tab.clone(), how, size);
        }
        (tab.open_tab)(to);
        None
    }

    fn policy(&self, action: &WKNavigationAction) -> WKNavigationActionPolicy {
        use WKNavigationActionPolicy as May;
        let i = self.ivars();
        let Some(tab) = &i.tab else { return May::Allow };
        let (to, kind) = (asked_for(action), unsafe { action.navigationType() });
        let link = kind == WKNavigationType::LinkActivated;
        // Cmd+click and the middle button open a link in a new tab.
        let aside = unsafe { action.modifierFlags().contains(NSEventModifierFlags::NSEventModifierFlagCommand) || action.buttonNumber() > 1 };
        if link && aside && to.starts_with("http") {
            (tab.open_tab)(to);
            return May::Cancel;
        }
        if unsafe { action.shouldPerformDownload() } {
            return if i.wry.is_some() { May::Download } else { May::Cancel };
        }
        if link && ["mailto:", "tel:"].iter().any(|s| to.starts_with(s)) {
            // (A script can click a link, too. And what is clicked in a small window isn't known.)
            let clicked = i.window.is_none() && tab.guard.may_open_program();
            if let Some(url) = unsafe { action.request().URL() }.filter(|_| clicked) {
                crate::app_macos::open_elsewhere(&url);
            }
            return May::Cancel;
        }
        // (No frame yet: `new_window` is asked next. And a frame in the page may go anywhere.)
        if !unsafe { action.targetFrame() }.is_some_and(|f| unsafe { f.isMainFrame() }) || i.window.is_some() {
            return May::Allow;
        }
        if !(tab.allowed)(to.clone()) {
            return May::Cancel;
        }
        let shown = i.shown.borrow().clone();
        if to.contains('#') && crate::address_change(&shown, &to) != Some(true) {
            return May::Allow; // within the page
        }
        let again = matches!(kind, WKNavigationType::BackForward | WKNavigationType::Reload);
        let led_on = i.under_way.get() && kind == WKNavigationType::Other;
        if tab.guard.may_leave(&shown, &to, 0, led_on, again) { May::Allow } else { May::Cancel }
    }

    /// In place of a page that can't be loaded, which would otherwise just be white.
    fn say_why(&self, page: &WKWebView, error: &NSError) {
        const CANCELLED: isize = -999;
        if error.domain().to_string() != "NSURLErrorDomain" || error.code() == CANCELLED {
            return;
        }
        let Some(url) = (unsafe { error.userInfo().objectForKey(&*NSString::from_str("NSErrorFailingURLKey")) }).map(|u| unsafe { Retained::cast::<NSURL>(u) }) else { return };
        if let Some(tab) = &self.ivars().tab {
            tab.guard.expect("");
        }
        let safe = |t: String| t.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
        let host = safe(site(&unsafe { url.absoluteString() }.map(|u| u.to_string()).unwrap_or_default()));
        let html = format!(
            "<!doctype html><meta charset=utf-8><meta name=color-scheme content='light dark'><title>{host}</title><body style='font:15px system-ui;max-width:34em;margin:18vh auto;padding:0 2em'><h1 style='font-size:22px'>This page can't be opened</h1><p>{}<p style='opacity:.6'>{host} ({})",
            safe(error.localizedDescription().to_string()), error.code()
        );
        let request = unsafe { NSURLRequest::requestWithURL(&url) };
        // (this way, loading it again asks the site again)
        let _: Option<Retained<AnyObject>> = unsafe { msg_send_id![page, loadSimulatedRequest: &*request, responseHTMLString: &*NSString::from_str(&html)] };
    }
}

fn asked_for(action: &WKNavigationAction) -> String {
    unsafe { action.request().URL().and_then(|u| u.absoluteString()) }.map(|u| u.to_string()).unwrap_or_default()
}
fn address(page: &WKWebView) -> String {
    unsafe { page.URL().and_then(|u| u.absoluteString()) }.map(|u| u.to_string()).unwrap_or_default()
}
/// `https://a.test:1/b` is `https://a.test:1`.
fn site(url: &str) -> String {
    url.split('/').take(3).collect::<Vec<_>>().join("/")
}
/// As a browser writes it in the header of that name. The engine says it, not the page.
fn origin(from: &WKFrameInfo) -> String {
    let o = unsafe { from.securityOrigin() };
    let (scheme, host, port) = unsafe { (o.protocol(), o.host(), o.port()) };
    let port = if port == 0 { String::new() } else { format!(":{port}") };
    if host.is_empty() { "null".into() } else { format!("{scheme}://{host}{port}") }
}
fn says(from: &WKFrameInfo) -> String {
    match origin(from).as_str() {
        "null" => "This page says".into(),
        o => format!("{o} says"),
    }
}
fn is_attachment(r: &objc2_foundation::NSURLResponse) -> bool {
    let is_http: bool = unsafe { msg_send![r, respondsToSelector: sel!(valueForHTTPHeaderField:)] };
    if !is_http {
        return false;
    }
    let how: Option<Retained<NSString>> = unsafe { msg_send_id![r, valueForHTTPHeaderField: &*NSString::from_str("Content-Disposition")] };
    how.is_some_and(|h| h.to_string().trim_start().to_ascii_lowercase().starts_with("attachment"))
}

/// Has `d` live as long as the page.
fn keep(page: &WKWebView, d: &Delegate) {
    static KEY: u8 = 0;
    unsafe {
        objc2::ffi::objc_setAssociatedObject(
            (page as *const WKWebView).cast_mut().cast(),
            (&raw const KEY).cast::<c_void>(),
            (d as *const Delegate).cast_mut().cast(),
            objc2::ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        )
    };
}

fn take_over(webview: &wry::WebView, tab: Option<Tab>) -> Retained<Delegate> {
    let mtm = MainThreadMarker::new().expect("webviews live on the main thread");
    let page = webview.webview();
    let wry = unsafe {
        let nav = page.navigationDelegate().map(|d| Weak::from_retained(&Retained::cast::<NSObject>(d)));
        let ui = page.UIDelegate().map(|d| Weak::from_retained(&Retained::cast::<NSObject>(d)));
        nav.zip(ui)
    };
    let d = Delegate::new(mtm, tab.map(Rc::new), wry, None);
    keep(&page, &d);
    unsafe {
        page.setNavigationDelegate(Some(ProtocolObject::from_ref(&*d)));
        page.setUIDelegate(Some(ProtocolObject::from_ref(&*d)));
    }
    d
}

/// The toolbar gets the same, but for what a tab may do.
pub fn protect(toolbar: &wry::WebView) {
    take_over(toolbar, None);
}

/// Before the tab's first page is loaded.
pub fn install(webview: &wry::WebView, tab: Tab) {
    let clicks = tab.guard.script();
    let d = take_over(webview, Some(tab));
    let mtm = MainThreadMarker::new().expect("webviews live on the main thread");
    unsafe {
        let pages = webview.manager();
        // (Not wry's way: that falls over a page whose address it can't read.)
        pages.addScriptMessageHandler_name(ProtocolObject::from_ref(&*d), &NSString::from_str("ipc"));
        // clicks.js, in frames too: a sign-in button is often in one.
        pages.addUserScript(&WKUserScript::initWithSource_injectionTime_forMainFrameOnly(mtm.alloc(), &NSString::from_str(&clicks), WKUserScriptInjectionTime::AtDocumentStart, false));
        webview.webview().configuration().preferences().setJavaScriptCanOpenWindowsAutomatically(false);
    }
}

fn small_window(tab: Rc<Tab>, how: &WKWebViewConfiguration, (w, h): (Option<f64>, Option<f64>)) -> Option<Retained<WKWebView>> {
    let mtm = MainThreadMarker::new()?;
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w.unwrap_or(600.0).clamp(200.0, 1600.0), h.unwrap_or(640.0).clamp(200.0, 1200.0)));
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable | NSWindowStyleMask::Miniaturizable;
    unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(mtm.alloc(), frame, style, NSBackingStoreType::NSBackingStoreBuffered, false);
        window.setReleasedWhenClosed(false);
        // (what WolfLite's scripts know about the tab is not for this page)
        let pages = WKUserContentController::new();
        crate::blocking_macos::add_to(&pages);
        how.setUserContentController(&pages);
        let page = WKWebView::initWithFrame_configuration(mtm.alloc(), frame, how);
        let d = Delegate::new(mtm, Some(tab), None, Some(window.clone()));
        page.setNavigationDelegate(Some(ProtocolObject::from_ref(&*d)));
        page.setUIDelegate(Some(ProtocolObject::from_ref(&*d)));
        window.setDelegate(Some(ProtocolObject::from_ref(&*d)));
        window.setContentView(Some(&page));
        window.center();
        window.makeKeyAndOrderFront(None);
        SMALL.with_borrow_mut(|s| s.push(d));
        Some(page)
    }
}

/// Now and then: did the page change its own address? (YouTube going to the next video does.)
pub fn look(webview: &wry::WebView) {
    let page = webview.webview();
    let Some(d) = (unsafe { page.navigationDelegate() }) else { return };
    let ours: bool = unsafe { msg_send![&*d, isKindOfClass: Delegate::class()] };
    if !ours || unsafe { page.isLoading() } {
        return;
    }
    let d = unsafe { Retained::cast::<Delegate>(d) };
    let (Some(tab), now) = (&d.ivars().tab, address(&page)) else { return };
    let before = d.ivars().shown.borrow().clone();
    if let (false, Some(visit)) = (before.is_empty() || now.is_empty(), crate::address_change(&before, &now)) {
        d.ivars().shown.replace(now.clone());
        (tab.moved)(&now, visit);
    }
}

/// What a key asks for.
pub fn act(webview: &wry::WebView, guard: &Guard, what: &str) {
    let page = webview.webview();
    unsafe {
        let zoom = |by: f64| page.setPageZoom((page.pageZoom() * by).clamp(0.3, 5.0));
        match what {
            "bigger" => zoom(1.1),
            "smaller" => zoom(1.0 / 1.1),
            "usual" => page.setPageZoom(1.0),
            "print" => drop(webview.print()),
            _ => {
                guard.expect("");
                match what {
                    "reload" => page.reload(),
                    "back" => page.goBack(),
                    _ => page.goForward(),
                };
            }
        }
    }
}

/// Downloads go to your Downloads folder, and never replace a file.
pub fn with_downloads(builder: wry::WebViewBuilder<'_>) -> wry::WebViewBuilder<'_> {
    let going = Rc::new(RefCell::new(Vec::<(String, PathBuf)>::new()));
    let done = going.clone();
    builder
        .with_download_started_handler(move |url, to| {
            let folder = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Downloads");
            let _ = std::fs::create_dir_all(&folder);
            *to = crate::downloads::free_name(&folder, &to.to_string_lossy());
            going.borrow_mut().push((url, to.clone()));
            true
        })
        .with_download_completed_handler(move |url, _, ok| {
            let mut all = done.borrow_mut();
            let Some(i) = all.iter().position(|(u, _)| *u == url) else { return };
            let (_, file) = all.remove(i);
            if ok {
                quarantine(&file);
            }
        })
}

/// Marks it as something from the internet, if the engine hasn't: macOS then checks a program
/// before it is opened for the first time.
fn quarantine(file: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(file) = std::ffi::CString::new(file.as_os_str().as_bytes()) else { return };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs());
    let mark = format!("0083;{now:08x};WolfLite;");
    // (XATTR_CREATE: one that is there stays)
    unsafe { libc::setxattr(file.as_ptr(), c"com.apple.quarantine".as_ptr(), mark.as_ptr().cast(), mark.len(), 0, libc::XATTR_CREATE) };
}
