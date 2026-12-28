//! Linux: was a dragged tab let go, or did Escape end the drag? The toolbar's page can't tell.
//! X11 says so. Wayland gives the same news for both, but there the keyboard comes back to the
//! window when a drag ends: if Escape did it, the key is still down then and is let go shortly
//! after. (Held for longer than [`WAIT`], it counts as let go: the tab gets a window.)
//! Nor does the page learn where the mouse was then. (Under Wayland nobody does.)

use gtk::gdk::DragCancelReason;
use gtk::prelude::*;
use std::cell::RefCell;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use wry::WebViewExtUnix;

/// How long Escape is waited for. (The server waits 500 ms for the answer.)
const WAIT: Duration = Duration::from_millis(300);

/// How tall the tab strip is (`--strip-h` in chrome.html).
const STRIP: i32 = 40;

#[derive(Default)]
struct Drag {
    ended: Option<Instant>,
    /// None: nobody knows yet.
    cancelled: Option<bool>,
    asked: Option<Sender<bool>>,
    /// Where the mouse was, on the whole desktop.
    at: Option<tao::dpi::LogicalPosition<i32>>,
}

thread_local!(static DRAG: RefCell<Drag> = RefCell::default());

fn settle(cancelled: bool) {
    DRAG.with_borrow_mut(|d| {
        d.cancelled = Some(cancelled);
        if let Some(reply) = d.asked.take() {
            let _ = reply.send(cancelled);
        }
    });
}

/// For each toolbar: how its drags end.
pub fn install(chrome: &wry::WebView) {
    chrome.webview().connect_drag_begin(|view, drag| {
        DRAG.set(Drag::default());
        let view = view.downgrade();
        drag.connect_cancel(move |drag, why| {
            let (_, x, y) = drag.device().position();
            DRAG.with_borrow_mut(|d| (d.ended, d.at) = (Some(Instant::now()), Some((x, y).into())));
            match why {
                DragCancelReason::UserCancelled => settle(true),
                // (A mouse that stayed still once the drag began never entered the strip it is over.)
                DragCancelReason::NoTarget => settle(view.upgrade().is_some_and(|v| over_strip(&v, x, y))),
                _ => {} // (Wayland)
            }
        });
    });
}

/// Is this place on the desktop in the tab strip? (X11 only.)
fn over_strip(view: &impl IsA<gtk::Widget>, x: i32, y: i32) -> bool {
    let Some(window) = view.window() else { return false };
    let (_, left, top) = window.origin();
    (left..left + view.allocated_width()).contains(&x) && (top..top + STRIP).contains(&y)
}

/// For each window: Escape is let go.
pub fn watch_keys(window: &gtk::ApplicationWindow) {
    window.connect_key_release_event(|_, e| {
        let just_now = DRAG.with_borrow(|d| d.cancelled.is_none() && d.ended.is_some_and(|t| t.elapsed() < WAIT));
        if just_now && e.keyval() == gtk::gdk::keys::constants::Escape {
            settle(true);
        }
        gtk::glib::Propagation::Proceed
    });
}

/// Where the last one ended.
pub fn ended_at() -> Option<tao::dpi::LogicalPosition<i32>> {
    DRAG.with_borrow(|d| d.at)
}

/// Answers once it is known.
pub fn was_cancelled(reply: Sender<bool>) {
    let (known, ended) = DRAG.with_borrow(|d| (d.cancelled, d.ended));
    let left = ended.map_or(Duration::ZERO, |t| WAIT.saturating_sub(t.elapsed()));
    if known.is_some() || left.is_zero() {
        let _ = reply.send(known.unwrap_or(false));
        return;
    }
    DRAG.with_borrow_mut(|d| d.asked = Some(reply));
    gtk::glib::timeout_add_local_once(left, || {
        if DRAG.with_borrow(|d| d.asked.is_some()) {
            settle(false);
        }
    });
}
