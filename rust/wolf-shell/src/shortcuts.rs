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
        (0x4E, false) => Some("n"),     // N: new window
        (0x44, false) => Some("d"),     // D: bookmark this page
        (0x42, true) => Some("bar"),    // Shift+B: the bookmarks bar
        (0x4E | 0x50, true) => Some("private"), // Shift+N, Shift+P: a private window
        _ => None,
    }
}

/// Linux: the window sees a key before the page in it does.
#[cfg(target_os = "linux")]
pub fn install(window: &gtk::ApplicationWindow, proxy: crate::Teller) {
    use gtk::{gdk::ModifierType, glib::Propagation, prelude::*};
    // Holding the keys down repeats them: close one tab, not every tab.
    let held = std::rc::Rc::new(std::cell::Cell::new(None));
    let up = held.clone();
    window.connect_key_release_event(move |_, _| {
        up.set(None);
        Propagation::Proceed
    });
    window.connect_key_press_event(move |_, e| {
        let has = |m| e.state().contains(m);
        let letter = e.keyval().to_unicode().filter(char::is_ascii).map_or(0, |c| c.to_ascii_uppercase() as u32);
        let Some(key) = shortcut(letter, has(ModifierType::CONTROL_MASK), has(ModifierType::SHIFT_MASK), has(ModifierType::MOD1_MASK)) else {
            return Propagation::Proceed;
        };
        if held.replace(Some(key)) != Some(key) {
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
        assert_eq!(shortcut(0x54, false, false, false), None, "a plain T is typing");
        assert_eq!(shortcut(0x54, true, true, false), Some("reopen"));
        assert_eq!((shortcut(0x44, true, false, false), shortcut(0x42, true, true, false)), (Some("d"), Some("bar")), "bookmarks");
        assert_eq!((shortcut(0x44, true, true, false), shortcut(0x42, true, false, false)), (None, None));
        assert_eq!((shortcut(0x4E, true, true, false), shortcut(0x50, true, true, false)), (Some("private"), Some("private")));
        assert_eq!(shortcut(0x50, true, false, false), None, "Ctrl+P prints");
        assert_eq!(shortcut(0x57, true, true, false), None, "Ctrl+Shift+W is something else");
        assert_eq!(shortcut(0x4C, true, false, true), None, "Ctrl+Alt (AltGr) types a character");
        assert_eq!(shortcut(0x52, true, false, false), None, "Ctrl+R stays with WebView2");
        assert_eq!(shortcut(0x43, true, false, false), None, "Ctrl+C copies");
    }
}
