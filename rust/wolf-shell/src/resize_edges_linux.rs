//! Linux: resize edges for the frameless window that are easy to grab.
//!
//! As on Windows (resize_edges.rs), the web pages fill the whole window and take the mouse
//! at its edges. So an invisible strip lies over the pages along each edge: pointing at it
//! shows the resize cursor, and pressing it lets the desktop resize the window. They are
//! hidden while the window is maximized or fullscreen.
use gtk::gdk::{Cursor, EventMask, WindowEdge, WindowState};
use gtk::glib::Propagation;
use gtk::prelude::*;
use gtk::Align;

/// Thickness in logical px: sides and bottom, and a thinner top (it lies over the tab strip
/// and the window buttons). The same as on Windows.
const SIDE: i32 = 6;
const TOP: i32 = 4;
/// How far along an edge from a corner a diagonal resize starts.
const CORNER: f64 = 16.0;

/// Puts the edges around `pages`. Returns what to put in the window instead of `pages`.
pub fn around(pages: &impl IsA<gtk::Widget>, window: &gtk::ApplicationWindow) -> gtk::Overlay {
    let overlay = gtk::Overlay::new();
    overlay.add(pages);
    let strips: Vec<gtk::EventBox> = [
        (Align::Fill, Align::Start, -1, TOP),
        (Align::Fill, Align::End, -1, SIDE),
        (Align::Start, Align::Fill, SIDE, -1),
        (Align::End, Align::Fill, SIDE, -1),
    ]
    .into_iter()
    .map(|(across, down, w, h)| {
        let strip = gtk::EventBox::new();
        strip.set_visible_window(false); // takes the mouse, draws nothing
        strip.set_halign(across);
        strip.set_valign(down);
        strip.set_size_request(w, h);
        strip.add_events(EventMask::POINTER_MOTION_MASK | EventMask::BUTTON_PRESS_MASK);
        let win = window.clone();
        strip.connect_motion_notify_event(move |strip, e| {
            if let (Some(edge), Some(surface)) = (at(strip, &win, e.position()), e.window()) {
                surface.set_cursor(Cursor::from_name(&surface.display(), cursor(edge)).as_ref());
            }
            Propagation::Stop
        });
        let win = window.clone();
        strip.connect_button_press_event(move |strip, e| {
            if let (1, Some(edge)) = (e.button(), at(strip, &win, e.position())) {
                let (x, y) = e.root();
                win.begin_resize_drag(edge, 1, x as i32, y as i32, e.time());
            }
            Propagation::Stop
        });
        overlay.add_overlay(&strip);
        strip
    })
    .collect();
    window.connect_window_state_event(move |_, e| {
        let covers = e.new_window_state().intersects(WindowState::MAXIMIZED | WindowState::FULLSCREEN);
        strips.iter().for_each(|s| s.set_visible(!covers));
        Propagation::Proceed
    });
    overlay
}

/// Which edge a point on a strip means.
fn at(strip: &gtk::EventBox, window: &gtk::ApplicationWindow, (x, y): (f64, f64)) -> Option<WindowEdge> {
    let (left, top) = strip.translate_coordinates(window, 0, 0)?;
    Some(edge(left as f64 + x, top as f64 + y, window.allocated_width() as f64, window.allocated_height() as f64))
}

/// The edge nearest to a point on the strips, or the corner if one is near.
fn edge(x: f64, y: f64, w: f64, h: f64) -> WindowEdge {
    let (left, right, up, down) = (x < CORNER, x >= w - CORNER, y < CORNER, y >= h - CORNER);
    match (left, right, up, down) {
        (true, _, true, _) => WindowEdge::NorthWest,
        (_, true, true, _) => WindowEdge::NorthEast,
        (true, _, _, true) => WindowEdge::SouthWest,
        (_, true, _, true) => WindowEdge::SouthEast,
        (true, ..) => WindowEdge::West,
        (_, true, ..) => WindowEdge::East,
        (_, _, true, _) => WindowEdge::North,
        _ => WindowEdge::South,
    }
}

fn cursor(edge: WindowEdge) -> &'static str {
    match edge {
        WindowEdge::NorthWest => "nw-resize",
        WindowEdge::North => "n-resize",
        WindowEdge::NorthEast => "ne-resize",
        WindowEdge::West => "w-resize",
        WindowEdge::East => "e-resize",
        WindowEdge::SouthWest => "sw-resize",
        WindowEdge::SouthEast => "se-resize",
        _ => "s-resize",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_and_corners() {
        for (x, y, want) in [
            (0.0, 400.0, WindowEdge::West),
            (5.0, 400.0, WindowEdge::West),
            (999.0, 400.0, WindowEdge::East),
            (500.0, 3.0, WindowEdge::North),
            (500.0, 799.0, WindowEdge::South),
            (3.0, 12.0, WindowEdge::NorthWest),
            (990.0, 2.0, WindowEdge::NorthEast),
            (12.0, 798.0, WindowEdge::SouthWest),
            (998.0, 790.0, WindowEdge::SouthEast),
        ] {
            assert_eq!(edge(x, y, 1000.0, 800.0), want, "{x},{y}");
        }
    }
}
