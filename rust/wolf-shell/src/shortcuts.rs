//! The toolbar's keyboard shortcuts. While a page has the focus the page gets every key, so
//! the shell looks at each one first and passes these on to the toolbar (on Windows in
//! tab_events.rs).

/// The toolbar shortcut a key press stands for, if any (`vk` is a Windows virtual-key code).
pub fn shortcut(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<&'static str> {
    // Ctrl+Alt is AltGr on many keyboards: that types a character, it isn't a shortcut.
    if !ctrl || alt {
        return None;
    }
    match (vk, shift) {
        (0x54, false) => Some("t"),     // T: new tab
        (0x54, true) => Some("reopen"), // Shift+T: the tab closed last
        (0x57, false) => Some("w"),     // W: close tab
        (0x4C, false) => Some("l"),     // L: address bar
        (0x4C, true) => Some("pass"),   // Shift+L: the login for this page
        (0x4E, false) => Some("n"),     // N: new window
        (0x44, false) => Some("d"),     // D: bookmark this page
        (0x42, true) => Some("bar"),    // Shift+B: the bookmarks bar
        (0x4E | 0x50, true) => Some("private"), // Shift+N, Shift+P: a private window
        (0x09, false) => Some("next"),  // Tab: the next tab
        (0x09, true) => Some("prev"),
        (0x31..=0x39, false) => Some(["1", "2", "3", "4", "5", "6", "7", "8", "9"][vk as usize - 0x31]), // that tab; 9: the last
        _ => None,
    }
}

/// Linux: keys for the page that WebKitGTK leaves to the browser. (WebView2 has its own.)
#[cfg(target_os = "linux")]
fn for_the_page(e: &gtk::gdk::EventKey) -> Option<&'static str> {
    use gtk::gdk::{keys::constants as key, ModifierType};
    let has = |m| e.state().contains(m);
    let (ctrl, alt) = (has(ModifierType::CONTROL_MASK), has(ModifierType::MOD1_MASK));
    Some(match (e.keyval(), ctrl, alt) {
        (key::F5, _, false) | (key::r | key::R, true, false) => "page:reload",
        (key::plus | key::equal | key::KP_Add, true, false) => "page:bigger",
        (key::minus | key::KP_Subtract, true, false) => "page:smaller",
        (key::_0 | key::KP_0, true, false) => "page:usual",
        (key::f | key::F, true, false) => "page:find",
        (key::p, true, false) => "page:print",
        (key::Left, false, true) => "page:back",
        (key::Right, false, true) => "page:forward",
        _ => return None,
    })
}

/// Linux: a key that may be for the list of logins at a field (passwords.rs). "": any other.
#[cfg(target_os = "linux")]
fn for_the_list(e: &gtk::gdk::EventKey) -> &'static str {
    use gtk::gdk::{keys::constants as key, ModifierType as M};
    if e.state().intersects(M::CONTROL_MASK | M::MOD1_MASK | M::SHIFT_MASK | M::SUPER_MASK) {
        return "";
    }
    match e.keyval() {
        key::Down | key::KP_Down => "down",
        key::Up | key::KP_Up => "up",
        key::Return | key::KP_Enter => "enter",
        key::Escape => "esc",
        _ => "",
    }
}

/// Linux: the window sees a key before the page in it does. `toolbar`: has that the keyboard?
#[cfg(target_os = "linux")]
pub fn install(window: &gtk::ApplicationWindow, proxy: crate::Teller, win: u64, toolbar: impl Fn() -> bool + 'static) {
    use gtk::{gdk::ModifierType, glib::Propagation, prelude::*};
    // Holding the keys down repeats them: close one tab, not every tab.
    let held = std::rc::Rc::new(std::cell::Cell::new(None));
    let up = held.clone();
    let taken = std::rc::Rc::new(std::cell::Cell::new(None));
    let t = taken.clone();
    window.connect_key_release_event(move |_, e| {
        up.set(None);
        if t.get() == Some(e.keyval()) {
            t.set(None);
            return Propagation::Stop;
        }
        Propagation::Proceed
    });
    window.connect_key_press_event(move |_, e| {
        if !toolbar() && crate::passwords::takes_key(win, for_the_list(e)) {
            taken.set(Some(e.keyval()));
            return Propagation::Stop;
        }
        let has = |m| e.state().contains(m);
        let letter = e.keyval().to_unicode().filter(char::is_ascii).map_or(0, |c| c.to_ascii_uppercase() as u32);
        let letter = if e.keyval() == gtk::gdk::keys::constants::ISO_Left_Tab || e.keyval() == gtk::gdk::keys::constants::Tab { 9 } else { letter };
        let Some(key) = for_the_page(e).or_else(|| shortcut(letter, has(ModifierType::CONTROL_MASK), has(ModifierType::SHIFT_MASK), has(ModifierType::MOD1_MASK))) else {
            return Propagation::Proceed;
        };
        if held.replace(Some(key)) != Some(key) || key == "next" || key == "prev" || key.starts_with("page:b") || key.starts_with("page:s") {
            let _ = proxy.send_event(wl_demo::ShellCommand::Shortcut { key: key.to_string() });
        }
        Propagation::Stop
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_toolbars_shortcuts_work_in_pages_and_nothing_else_is_taken() {
        assert_eq!(shortcut(0x54, true, false, false), Some("t"));
        assert_eq!(shortcut(0x57, true, false, false), Some("w"));
        assert_eq!(shortcut(0x4C, true, false, false), Some("l"));
        assert_eq!(shortcut(0x4C, true, true, false), Some("pass"));
        assert_eq!(shortcut(0x54, false, false, false), None, "a plain T is typing");
        assert_eq!(shortcut(0x54, true, true, false), Some("reopen"));
        assert_eq!((shortcut(0x44, true, false, false), shortcut(0x42, true, true, false)), (Some("d"), Some("bar")), "bookmarks");
        assert_eq!((shortcut(0x44, true, true, false), shortcut(0x42, true, false, false)), (None, None));
        assert_eq!((shortcut(0x4E, true, true, false), shortcut(0x50, true, true, false)), (Some("private"), Some("private")));
        assert_eq!(shortcut(0x50, true, false, false), None, "Ctrl+P prints");
        assert_eq!(shortcut(0x57, true, true, false), None, "Ctrl+Shift+W is something else");
        assert_eq!(shortcut(0x4C, true, false, true), None, "Ctrl+Alt (AltGr) types a character");
        assert_eq!((shortcut(0x09, true, false, false), shortcut(0x09, true, true, false)), (Some("next"), Some("prev")));
        assert_eq!((shortcut(0x31, true, false, false), shortcut(0x39, true, false, false), shortcut(0x30, true, false, false)), (Some("1"), Some("9"), None));
        assert_eq!(shortcut(0x52, true, false, false), None, "Ctrl+R stays with WebView2");
        assert_eq!(shortcut(0x43, true, false, false), None, "Ctrl+C copies");
    }
}
