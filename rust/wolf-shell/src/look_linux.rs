//! Light or dark on Linux. Desktops say in several ways what the computer's look is, and
//! WebKitGTK only knows some of them, so WolfLite asks itself and tells GTK: that holds for the
//! window, its menus, WolfLite's own pages and what websites are told.

use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use wl_demo::Theme;

const PORTAL: (&str, &str, &str) = ("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Settings");
const LOOK: (&str, &str) = ("org.freedesktop.appearance", "color-scheme");

thread_local! {
    /// What the portal said last: 0 no preference, 1 dark, 2 light.
    static SAID: Cell<u32> = const { Cell::new(0) };
    static DESKTOP: RefCell<Option<gio::Settings>> = const { RefCell::new(None) };
    /// GTK's theme, and whether it was to be dark, before anything was changed here.
    static FIRST: RefCell<Option<(String, bool)>> = const { RefCell::new(None) };
    static SETTING: Cell<bool> = const { Cell::new(false) };
    static DARK: Cell<bool> = const { Cell::new(false) };
}

/// Once, before the first window. `changed` is called when the computer's look may be another.
/// Nothing here waits for the portal: until it answers, the other ways count.
pub fn begin(changed: impl Fn() + Clone + 'static) {
    // (GLib ends the program if one asks for settings that aren't installed)
    let desktop = gio::SettingsSchemaSource::default()
        .and_then(|s| s.lookup("org.gnome.desktop.interface", true))
        .filter(|s| s.has_key(LOOK.1))
        .map(|s| gio::Settings::new_full(&s, None::<&gio::SettingsBackend>, None));
    if let Some(d) = &desktop {
        let changed = changed.clone();
        d.connect_changed(Some(LOOK.1), move |_, _| changed());
    }
    DESKTOP.set(desktop);
    if let Some(s) = gtk::Settings::default() {
        let changed = changed.clone();
        s.connect_gtk_theme_name_notify(move |_| {
            if !SETTING.get() {
                changed();
            }
        });
    }
    gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
        let Ok(bus) = bus else { return };
        let heard = move |v: &glib::Variant| {
            if let Some(n) = number(v) {
                if SAID.replace(n) != n {
                    changed();
                }
            }
        };
        let now = heard.clone();
        // (GIO keeps the connection for as long as the program runs)
        bus.signal_subscribe(Some(PORTAL.0), Some(PORTAL.2), Some("SettingChanged"), Some(PORTAL.1), Some(LOOK.0), gio::DBusSignalFlags::NONE, move |_, _, _, _, _, v| {
            if v.n_children() == 3 && v.child_value(1).str() == Some(LOOK.1) {
                heard(&v.child_value(2));
            }
        });
        bus.call(Some(PORTAL.0), PORTAL.1, PORTAL.2, "Read", Some(&LOOK.to_variant()), None, gio::DBusCallFlags::NONE, 5000, gio::Cancellable::NONE, move |r| {
            if let Some(v) = r.ok().filter(|v| v.n_children() == 1) {
                now(&v.child_value(0));
            }
        });
    });
}

/// The number in a value that is wrapped once or twice, by the age of the portal.
fn number(v: &glib::Variant) -> Option<u32> {
    if v.is::<glib::Variant>() {
        return number(&v.child_value(0));
    }
    v.get::<u32>()
}

fn is_dark_word(w: &str) -> bool {
    w.eq_ignore_ascii_case("dark")
}

/// Mint-Y-Dark-Purple, Yaru-dark, Adwaita:dark
fn sounds_dark(theme: &str) -> bool {
    theme.split(|c: char| !c.is_alphanumeric()).any(is_dark_word)
}

/// The light theme that belongs to a dark one: Mint-Y-Purple, Yaru, Adwaita.
fn light_name(theme: &str) -> String {
    theme.split_inclusive(|c: char| !c.is_alphanumeric()).filter(|w| !is_dark_word(w.trim_end_matches(|c: char| !c.is_alphanumeric()))).collect::<String>().trim_end_matches(|c: char| !c.is_alphanumeric()).to_string()
}

fn computer_is_dark(theme: &str, asked_for_dark: bool) -> bool {
    match SAID.get() {
        1 => return true,
        2 => return false,
        _ => {}
    }
    match DESKTOP.with_borrow(|d| d.as_ref().map(|d| d.string(LOOK.1).to_string())).as_deref() {
        Some("prefer-dark") => true,
        Some("prefer-light") => false,
        _ => asked_for_dark || sounds_dark(theme),
    }
}

/// Is WolfLite dark now?
pub fn is_dark() -> bool {
    DARK.get()
}

pub fn set(theme: Theme) {
    let Some(s) = gtk::Settings::default() else { return DARK.set(theme == Theme::Dark) };
    let now = || (s.gtk_theme_name().map(|n| n.to_string()).unwrap_or_default(), s.is_gtk_application_prefer_dark_theme());
    SETTING.set(true);
    {
        // (pages and menus hear of the outcome only, not of the steps to it)
        let _quiet = s.freeze_notify();
        let (name, asked) = match FIRST.with_borrow(Clone::clone) {
            None => {
                FIRST.set(Some(now()));
                now()
            }
            Some(first) => {
                s.reset_property("gtk-theme-name");
                s.reset_property("gtk-application-prefer-dark-theme");
                // That asks the desktop again, but not the file some desktops write it to.
                let (name, asked) = now();
                if name == "Adwaita" && first.0 != name { first } else { (name, asked) }
            }
        };
        let dark = match theme {
            Theme::System => computer_is_dark(&name, asked),
            Theme::Light => false,
            Theme::Dark => true,
        };
        let name = if !dark && sounds_dark(&name) { light_name(&name) } else { name };
        if now().0 != name {
            s.set_gtk_theme_name(Some(&name));
        }
        s.set_gtk_application_prefer_dark_theme(dark);
        DARK.set(dark);
    }
    SETTING.set(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_themes() {
        for (name, light) in [("Mint-Y-Dark-Purple", "Mint-Y-Purple"), ("Yaru-dark", "Yaru"), ("Adwaita:dark", "Adwaita"), ("Mint-Y-Dark", "Mint-Y")] {
            assert!(sounds_dark(name), "{name}");
            assert_eq!(light_name(name), light);
        }
        for name in ["Adwaita", "Mint-Y-Purple", "Darkness", "Arc-Darker", ""] {
            assert!(!sounds_dark(name), "{name}");
        }
    }

    #[test]
    fn what_the_portal_says_is_unwrapped() {
        assert_eq!(number(&1u32.to_variant()), Some(1));
        assert_eq!(number(&2u32.to_variant().to_variant()), Some(2));
        assert_eq!(number(&glib::Variant::from_variant(&glib::Variant::from_variant(&1u32.to_variant()))), Some(1));
        assert_eq!(number(&"dark".to_variant()), None);
    }
}
