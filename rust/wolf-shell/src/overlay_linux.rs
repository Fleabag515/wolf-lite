//! Linux: lets what drops down from the toolbar lie over the page (overlay.rs, for WebKitGTK).
//!
//! While a panel is open the toolbar's webview is made taller, over the page, which keeps its
//! size and place. Only the toolbar and the panel's rounded rectangle are drawn and take the
//! mouse: everywhere else the page can be seen and clicked.
use gtk::cairo::{RectangleInt, Region};
use gtk::glib::{translate::ToGlibPtr, Propagation};
use gtk::prelude::*;
use webkit2gtk::{SettingsExt, WebViewExt};
use wry::WebViewExtUnix;

/// The part that is there, in logical px of the webview. None: all of it.
pub type Shape = std::rc::Rc<std::cell::RefCell<Option<Region>>>;

/// As round as the panels are (chrome.html).
const RADIUS: i32 = 12;

/// For a webview that lies over another. Two that the graphics card draws don't do that rightly: the
/// page, or a black bar, came through the panel (seen with NVIDIA). So the upper one does without it.
pub fn draw_over_others(view: &webkit2gtk::WebView) {
    if let Some(settings) = WebViewExt::settings(view) {
        settings.set_hardware_acceleration_policy(webkit2gtk::HardwareAccelerationPolicy::Never);
    }
}

/// Makes a new toolbar draw only its shape. (GTK heeds a shape for the mouse, but not for what a
/// widget inside a window draws.)
pub fn install(chrome: &wry::WebView, shape: &Shape) {
    shape.replace(None);
    draw_over_others(&chrome.webview());
    let shape = shape.clone();
    chrome.webview().connect_draw(move |view, cr| {
        let shape = shape.borrow();
        let Some(region) = shape.as_ref() else { return Propagation::Proceed };
        for i in 0..region.num_rectangles() {
            let r = region.rectangle(i);
            cr.rectangle(r.x().into(), r.y().into(), r.width().into(), r.height().into());
        }
        cr.clip();
        // GTK undoes the clip after this handler, so the webview has to draw itself from here.
        let view: &gtk::Widget = view.upcast_ref();
        if let Some(draw) = view.class().as_ref().draw {
            // SAFETY: what GTK does next otherwise, with the same two arguments.
            unsafe { draw(view.to_glib_none().0, cr.to_glib_none().0) };
        }
        Propagation::Stop
    });
}

/// Shows a toolbar of `bar` px high and the panel (x, y, w, h), above the pages; or all there is.
pub fn clip(chrome: &wry::WebView, shape: &Shape, open: Option<(u32, [u32; 4])>) {
    let view = chrome.webview();
    let region = open.map(|(bar, panel)| region(bar as i32, panel.map(|v| v as i32)));
    if let Some(window) = view.toplevel().and_then(|t| t.window()) {
        // SAFETY: a function that is always there, or none; it is called on this thread only.
        unsafe { gtk::gdk::ffi::gdk_window_set_invalidate_handler(window.to_glib_none().0, region.is_some().then_some(all_of_it)) };
    }
    if *shape.borrow() == region {
        // (a tab that was shown meanwhile is on top)
        if let (Some(_), Some(w)) = (region, view.window()) {
            w.raise();
        }
        return;
    }
    view.input_shape_combine_region(region.as_ref());
    if let Some(w) = view.window() {
        w.raise();
    }
    shape.replace(region);
    // (all of the window: when a panel closes, this is for the last time)
    view.toplevel().unwrap_or(view.upcast()).queue_draw();
}

/// While a panel is open, the window is always drawn anew as a whole. WebKitGTK (2.52) draws a wrong
/// part of a page if not all of it is to be drawn: it turns its picture the right way up, but not the
/// place of that part (AcceleratedBackingStore::Buffer::paint). The bare window showed around the panel
/// then, until all was drawn again. That happened when only the toolbar's webview, which lies over the
/// page, was drawn, like after a wrong master password. (What the page itself changes, like a video,
/// always has the whole page drawn.)
unsafe extern "C" fn all_of_it(window: *mut gtk::gdk::ffi::GdkWindow, part: *mut gtk::cairo::ffi::cairo_region_t) {
    // SAFETY: GDK hands over its window and a region that may be changed in place.
    unsafe {
        let (width, height) = (gtk::gdk::ffi::gdk_window_get_width(window), gtk::gdk::ffi::gdk_window_get_height(window));
        gtk::cairo::ffi::cairo_region_union_rectangle(part, &mut gtk::cairo::ffi::cairo_rectangle_int_t { x: 0, y: 0, width, height });
    }
}

fn region(bar: i32, [x, y, w, h]: [i32; 4]) -> Region {
    // (wider than any window: the webview ends where the window does)
    let all = Region::create_rectangle(&RectangleInt::new(0, 0, 1 << 15, bar));
    let round = RADIUS.min(w / 2).min(h / 2).max(0);
    let add = |x, y, w, h| {
        let _ = all.union_rectangle(&RectangleInt::new(x, y, w, h));
    };
    for row in 0..round {
        // how far from the side the corner is at the middle of this row
        let up = round as f64 - row as f64 - 0.5;
        let side = (round as f64 - ((round * round) as f64 - up * up).sqrt()).round() as i32;
        add(x + side, y + row, w - 2 * side, 1);
        add(x + side, y + h - 1 - row, w - 2 * side, 1);
    }
    add(x, y + round, w, h - 2 * round);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_toolbar_and_the_panel_are_there() {
        let r = region(118, [300, 122, 280, 200]);
        for (x, y, there) in [
            (0, 0, true), (5000, 117, true), (0, 118, false), // the toolbar, and the page under it
            (440, 122, true), (440, 321, true), (440, 322, false), (300, 200, true), (579, 200, true),
            (299, 200, false), (580, 200, false), (440, 120, false),
            (300, 122, false), (579, 122, false), (300, 321, false), (579, 321, false), // its corners
        ] {
            assert_eq!(r.contains_point(x, y), there, "{x},{y}");
        }
        region(84, [0, 90, 1, 1]); // (too small to be round)
    }
}
