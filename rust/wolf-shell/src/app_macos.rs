//! macOS: the menu bar, the shortcut keys and some small things only this system has.

use std::cell::RefCell;
use std::path::Path;
use std::ptr::null_mut;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::sel;
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem};
use objc2_foundation::{MainThreadMarker, NSPoint, NSString};
use wry::WebViewExtMacOS;

use wl_demo::ShellCommand;

/// The menu bar. Without one, Cmd+C, Cmd+V and so on do nothing in a page. What WolfLite's own
/// keys do is in [`watch_keys`].
pub fn menu() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let item = |title: &str, action: Option<Sel>, key: &str| unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(mtm.alloc(), &NSString::from_str(title), action, &NSString::from_str(key)) };
    let bar = NSMenu::new(mtm);
    let add = |title: &str, items: &[(&str, Sel, &str)]| {
        let menu = unsafe { NSMenu::initWithTitle(mtm.alloc(), &NSString::from_str(title)) };
        for (name, action, key) in items {
            let entry = if name.is_empty() { NSMenuItem::separatorItem(mtm) } else { item(name, Some(*action), key) };
            menu.addItem(&entry);
        }
        let top = item(title, None, "");
        top.setSubmenu(Some(&menu));
        bar.addItem(&top);
        menu
    };
    let line = ("", sel!(self), "");
    add("WolfLite", &[
        ("Hide WolfLite", sel!(hide:), "h"),
        ("Show All", sel!(unhideAllApplications:), ""),
        line,
        ("Quit WolfLite", sel!(terminate:), "q"),
    ]);
    // (a capital letter means with Shift)
    add("Edit", &[
        ("Undo", sel!(undo:), "z"),
        ("Redo", sel!(redo:), "Z"),
        line,
        ("Cut", sel!(cut:), "x"),
        ("Copy", sel!(copy:), "c"),
        ("Paste", sel!(paste:), "v"),
        ("Paste and Match Style", sel!(pasteAsPlainText:), "V"),
        ("Select All", sel!(selectAll:), "a"),
    ]);
    let windows = add("Window", &[("Minimize", sel!(miniaturize:), "m"), ("Zoom", sel!(zoom:), "")]);
    let app = NSApplication::sharedApplication(mtm);
    app.setMainMenu(Some(&bar));
    unsafe { app.setWindowsMenu(Some(&windows)) };
}

thread_local! {
    /// WolfLite's windows, by the number the system gives them.
    static WINDOWS: RefCell<Vec<(isize, crate::Teller)>> = const { RefCell::new(Vec::new()) };
    /// The last press of the left mouse button.
    static PRESSED: RefCell<Option<Press>> = const { RefCell::new(None) };
}

struct Press {
    event: Retained<NSEvent>,
    /// Where on the screen that was, and where the button was let go of, if it has been.
    at: NSPoint,
    let_go: Option<NSPoint>,
}

/// Sees each key before the page does, for the window that `any` is in. (Windows in
/// tab_events.rs, Linux in shortcuts.rs.)
pub fn watch_keys(any: &wry::WebView, proxy: crate::Teller) {
    let first = WINDOWS.with_borrow_mut(|w| {
        w.push((unsafe { any.ns_window().windowNumber() }, proxy));
        w.len() == 1
    });
    if !first {
        return;
    }
    let seen = RcBlock::new(|event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let e = unsafe { event.as_ref() };
        match unsafe { e.r#type() } {
            NSEventType::LeftMouseDown => {
                PRESSED.set(unsafe { Retained::retain(event.as_ptr()) }.map(|event| Press { event, at: spot(e), let_go: None }));
                return event.as_ptr();
            }
            NSEventType::LeftMouseUp => {
                PRESSED.with_borrow_mut(|p| p.iter_mut().for_each(|p| p.let_go = Some(spot(e))));
                return event.as_ptr();
            }
            _ => {}
        }
        let (typed, flags, again, number) = unsafe { (e.charactersIgnoringModifiers(), e.modifierFlags(), e.isARepeat(), e.windowNumber()) };
        let has = |f| flags.contains(f);
        let typed = typed.and_then(|t| t.to_string().chars().next()).unwrap_or('\0');
        let Some(key) = key(typed, has(NSEventModifierFlags::NSEventModifierFlagCommand), has(NSEventModifierFlags::NSEventModifierFlagControl), has(NSEventModifierFlags::NSEventModifierFlagShift), has(NSEventModifierFlags::NSEventModifierFlagOption)) else {
            return event.as_ptr();
        };
        let Some(proxy) = WINDOWS.with_borrow(|w| w.iter().find(|(n, _)| *n == number).map(|(_, p)| p.clone())) else { return event.as_ptr() };
        // Holding the keys down repeats them: close one tab, not every tab.
        if !again || key == "next" || key == "prev" || key == "page:bigger" || key == "page:smaller" {
            let _ = proxy.send_event(ShellCommand::Shortcut { key: key.to_string() });
        }
        null_mut()
    });
    // (It is there until WolfLite ends.)
    std::mem::forget(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask(NSEventMask::KeyDown.0 | NSEventMask::LeftMouseDown.0 | NSEventMask::LeftMouseUp.0), &seen) });
}

/// What a key press stands for: a toolbar shortcut, or "page:" and what to do with the page.
fn key(typed: char, cmd: bool, ctrl: bool, shift: bool, option: bool) -> Option<&'static str> {
    // (Shift+Tab types a character of its own)
    if ctrl && !cmd && matches!(typed, '\t' | '\u{19}') {
        return crate::shortcuts::shortcut(9, true, shift, option);
    }
    if !cmd || ctrl || option {
        return None;
    }
    Some(match (typed, shift) {
        ('r', false) => "page:reload",
        ('+' | '=', _) => "page:bigger",
        ('-', false) => "page:smaller",
        ('0', false) => "page:usual",
        ('[', false) => "page:back",
        (']', false) => "page:forward",
        ('p', false) => "page:print",
        _ => return crate::shortcuts::shortcut(typed.to_ascii_uppercase() as u32, true, shift, false).filter(|_| typed.is_ascii_alphanumeric()),
    })
}

/// Has the window that `any` is in follow the mouse until its button is let go of. The toolbar
/// asks for it, and that takes a moment: what the mouse did since the press is made up for, also
/// if the button is up again by now. (tao's own way takes whatever event came last for the press,
/// and then the window stays behind, or where it is.)
pub fn drag(any: &wry::WebView) {
    let window = any.ns_window();
    let Some(press) = PRESSED.take().filter(|p| unsafe { p.event.windowNumber() == window.windowNumber() }) else { return };
    let now = press.let_go.unwrap_or_else(|| unsafe { NSEvent::mouseLocation() });
    let (dx, dy, at) = (now.x - press.at.x, now.y - press.at.y, window.frame().origin);
    // (a click that shakes a little is still a click)
    if dx.abs().max(dy.abs()) >= 3.0 {
        unsafe { window.setFrameOrigin(NSPoint::new(at.x + dx, at.y + dy)) };
    }
    if press.let_go.is_none() {
        window.performWindowDragWithEvent(&press.event);
    }
}

/// Where on the screen a mouse event was.
fn spot(e: &NSEvent) -> NSPoint {
    let at = unsafe { e.locationInWindow() };
    match MainThreadMarker::new().and_then(|m| unsafe { e.window(m) }) {
        Some(w) => unsafe { w.convertPointToScreen(at) },
        None => at,
    }
}

/// Is a mouse button down?
pub fn mouse_held() -> bool {
    unsafe { NSEvent::pressedMouseButtons() != 0 }
}

/// Does the system have memory to spare? (1: it is under no pressure.)
pub fn room_to_spare() -> bool {
    let (mut level, mut len) = (0i32, std::mem::size_of::<i32>());
    let got = unsafe { libc::sysctlbyname(c"kern.memorystatus_vm_pressure_level".as_ptr(), (&raw mut level).cast(), &mut len, null_mut(), 0) };
    got == 0 && level == 1
}

/// A name for what the engine keeps for this data folder: the same every time.
pub fn store_id(folder: &Path) -> [u8; 16] {
    // (FNV-1a. It has to tell a few folders apart, no more.)
    let hash = folder.to_string_lossy().bytes().fold(0x6c62272e07bb014262b821756295c58d_u128, |h, b| (h ^ b as u128).wrapping_mul(0x0000000001000000000000000000013b));
    hash.to_be_bytes()
}

/// Shows a message before there is a window.
pub fn say(title: &str, text: &str) {
    let script = "on run a\ndisplay alert (item 1 of a) message (item 2 of a) as critical\nend run";
    let _ = std::process::Command::new("/usr/bin/osascript").args(["-e", script, title, text]).output();
}

/// Opens an address with the program the system has for it (a mail program, say).
pub fn open_elsewhere(url: &objc2_foundation::NSURL) {
    let _: bool = unsafe { objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(url) };
}

/// An alert for `page` in the window it is in. `done` hears whether the first button was
/// pressed, what was typed, and whether the page is to stop asking (a button if `can_stop`).
pub fn ask(page: &objc2_web_kit::WKWebView, title: &str, text: &str, field: Option<String>, can_refuse: bool, can_stop: bool, done: impl Fn(bool, String, bool) + 'static) {
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSTextField};
    use objc2_foundation::{NSRect, NSSize};
    let (Some(mtm), Some(window)) = (MainThreadMarker::new(), page.window()) else { return done(false, String::new(), false) };
    let s = |t: &str| NSString::from_str(&short(t));
    unsafe {
        let alert: Retained<NSAlert> = NSAlert::new(mtm);
        alert.setMessageText(&s(title));
        alert.setInformativeText(&s(text));
        alert.addButtonWithTitle(&s("OK"));
        if can_refuse {
            alert.addButtonWithTitle(&s("Cancel"));
        }
        if can_stop {
            alert.addButtonWithTitle(&s("Don't let this page ask again"));
        }
        let stop = NSAlertFirstButtonReturn + 1 + can_refuse as isize;
        // (Cmd+Q works all the same.)
        alert.window().setPreventsApplicationTerminationWhenModal(false);
        let field = field.map(|t| {
            let f = NSTextField::textFieldWithString(&s(&t), mtm);
            f.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(260.0, 24.0)));
            alert.setAccessoryView(Some(&f));
            f
        });
        let ended = RcBlock::new(move |button| done(button == NSAlertFirstButtonReturn, field.as_ref().map(|f| f.stringValue().to_string()).unwrap_or_default(), button == stop));
        alert.beginSheetModalForWindow_completionHandler(&window, Some(&ended));
    }
}

/// As much of a page's text as leaves the buttons on the screen.
fn short(text: &str) -> String {
    let (mut lines, mut out) = (1, String::new());
    for (n, c) in text.chars().enumerate() {
        lines += matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}') as u32;
        if n == 1000 || lines > 20 {
            return out + "…";
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_of_a_mac_do_what_ctrl_does_elsewhere() {
        let cmd = |c, shift| key(c, true, false, shift, false);
        assert_eq!((cmd('t', false), cmd('T', true), cmd('w', false), cmd('l', false), cmd('1', false)), (Some("t"), Some("reopen"), Some("w"), Some("l"), Some("1")));
        assert_eq!((cmd('r', false), cmd('+', true), cmd('=', false), cmd('0', false), cmd('p', false), cmd('P', true)), (Some("page:reload"), Some("page:bigger"), Some("page:bigger"), Some("page:usual"), Some("page:print"), Some("private")));
        assert_eq!((key('\t', false, true, false, false), key('\u{19}', false, true, true, false)), (Some("next"), Some("prev")));
        for (c, cmd, ctrl, option) in [('t', false, false, false), ('t', false, true, false), ('t', true, false, true), ('c', true, false, false), ('q', true, false, false), ('\u{f700}', true, false, false), ('\t', false, false, false)] {
            assert_eq!(key(c, cmd, ctrl, false, option), None, "{c:?}");
        }
    }

    #[test]
    fn a_long_question_is_cut_off() {
        assert_eq!((short(""), short("a\nb")), (String::new(), "a\nb".into()));
        assert_eq!(short(&"é".repeat(5000)), "é".repeat(1000) + "…");
        assert_eq!(short(&"\u{2028}".repeat(5000)).chars().count(), 20);
    }

    #[test]
    fn each_data_folder_has_a_store_of_its_own() {
        let id = |p: &str| store_id(Path::new(p));
        assert_eq!(id("/a/b"), id("/a/b"));
        assert!(id("/a/b") != id("/a/c") && id("/a/b") != [0; 16]);
    }
}
