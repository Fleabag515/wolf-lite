//! Windows: lets the toolbar's suggestions panel draw over the page.
//!
//! The toolbar is its own webview, and a webview cannot paint outside its own
//! rectangle. While the panel is open the toolbar's webview is made taller, laid over
//! the page, and clipped (a window region) to the toolbar plus the panel's rounded
//! rectangle. The page stays visible and clickable everywhere else.

use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, SetWindowRgn, HRGN, RGN_OR};
use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
use wry::WebViewExtWindows;

/// The window that holds a webview (wry's container), which the region applies to.
fn host(webview: &wry::WebView) -> Option<HWND> {
    let controller: ICoreWebView2Controller = webview.controller();
    let mut hwnd = HWND::default();
    unsafe { controller.ParentWindow(&mut hwnd) }.ok()?;
    (!hwnd.is_invalid()).then_some(hwnd)
}

/// Gives a webview of `width` x `height` physical px round corners, and puts it above the pages.
pub fn round(webview: &wry::WebView, width: i32, height: i32, radius: i32) {
    let Some(hwnd) = host(webview) else { return };
    unsafe {
        SetWindowRgn(hwnd, CreateRoundRectRgn(0, 0, width + 1, height + 1, radius * 2, radius * 2), true);
        let _ = SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// Clips the toolbar's webview to `width` x `bar` (the toolbar) plus `panel`
/// (x, y, w, h) with corners of `radius`, all in physical px, and keeps it above the
/// pages. `None` removes the clip.
pub fn clip(webview: &wry::WebView, shape: Option<(i32, i32, RECT, i32)>) {
    let Some(hwnd) = host(webview) else { return };
    unsafe {
        let Some((width, bar, p, radius)) = shape else {
            SetWindowRgn(hwnd, HRGN::default(), true);
            return;
        };
        let region = CreateRectRgn(0, 0, width, bar);
        // +1: a round-rect region leaves out its right and bottom edges.
        let panel = CreateRoundRectRgn(p.left, p.top, p.right + 1, p.bottom + 1, radius * 2, radius * 2);
        CombineRgn(region, region, panel, RGN_OR);
        let _ = DeleteObject(panel);
        // The window owns the region from here on.
        SetWindowRgn(hwnd, region, true);
        let _ = SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}
