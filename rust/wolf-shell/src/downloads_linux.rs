//! Linux: where downloads go. Left to itself, WebKitGTK deletes a file that is there already
//! under the same name, and says nothing about any of it.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use gtk::glib;
use gtk::prelude::*;
use webkit2gtk::{Download, DownloadExt, WebContextExt, WebViewExt};
use wry::WebViewExtUnix;

thread_local! {
    static RUNNING: RefCell<Vec<Download>> = const { RefCell::new(Vec::new()) };
}

/// Stops all that are running. WebKit deletes what was there of the file.
pub fn stop_all() {
    // (let go of the list first: one that ends takes itself off it)
    let all = RUNNING.with(RefCell::take);
    all.iter().for_each(|d| d.cancel());
}

/// For all pages that share the web context of this one.
pub fn install(any: &wry::WebView) {
    let Some(context) = any.webview().context() else { return };
    context.connect_download_started(|_, download| {
        RUNNING.with(|r| r.borrow_mut().push(download.clone()));
        // (asked once the server has told the name)
        download.connect_decide_destination(|d, name| {
            let folder = glib::user_special_dir(glib::UserDirectory::Downloads)
                .filter(|p| *p != glib::home_dir())
                .unwrap_or_else(|| glib::home_dir().join("Downloads"));
            let _ = std::fs::create_dir_all(&folder);
            let Ok(uri) = glib::filename_to_uri(free_name(&folder, name), None) else { return false };
            d.set_destination(&uri);
            true
        });
        download.connect_failed(|d, _| say(d, "The download didn't work", None));
        // (comes after `failed` too)
        download.connect_finished(|d| {
            RUNNING.with(|r| r.borrow_mut().retain(|o| o != d));
            let Some((path, _)) = d.destination().and_then(|u| glib::filename_from_uri(&u).ok()) else { return };
            if path.is_file() {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                say(d, &format!("Saved {name}"), path.parent().map(Path::to_path_buf));
            }
        });
    });
}

/// `name` in `folder`, or "name (1)" and so on if that is taken.
fn free_name(folder: &Path, name: &str) -> PathBuf {
    let name: String = name.rsplit('/').next().unwrap_or("").chars().filter(|c| !c.is_control()).take(180).collect();
    let name = if name.trim_matches(['.', ' ']).is_empty() { "download".to_string() } else { name };
    let (stem, end) = match name.rfind('.').filter(|i| *i > 0) {
        Some(i) => name.split_at(if name[..i].ends_with(".tar") { i - 4 } else { i }),
        None => (name.as_str(), ""),
    };
    let taken = |p: &PathBuf| p.symlink_metadata().is_ok();
    std::iter::once(folder.join(&name)).chain((1..).map(|n| folder.join(format!("{stem} ({n}){end}")))).find(|p| !taken(p)).unwrap()
}

/// A line at the bottom of the window the download came from, for a while.
fn say(d: &Download, text: &str, folder: Option<PathBuf>) {
    let overlay = d.web_view().and_then(|w| w.toplevel()).and_then(|t| t.downcast::<gtk::Window>().ok()).and_then(|w| find_overlay(w.upcast_ref()));
    let Some(overlay) = overlay else { return };
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bar.set_halign(gtk::Align::End);
    bar.set_valign(gtk::Align::End);
    bar.set_margin_bottom(20);
    bar.set_margin_end(24);
    bar.style_context().add_class("background");
    bar.style_context().add_class("frame");
    let label = gtk::Label::new(Some(text));
    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    label.set_max_width_chars(48);
    label.set_margin_start(12);
    label.set_margin_end(4);
    bar.pack_start(&label, false, false, 8);
    let shut = {
        let bar = bar.clone();
        move || unsafe { bar.destroy() }
    };
    if let Some(uri) = folder.and_then(|f| glib::filename_to_uri(f, None).ok()) {
        let show = gtk::Button::with_label("Show in folder");
        let shut = shut.clone();
        show.connect_clicked(move |b| {
            let window = b.toplevel().and_then(|t| t.downcast::<gtk::Window>().ok());
            let _ = gtk::show_uri_on_window(window.as_ref(), &uri, gtk::current_event_time());
            shut();
        });
        bar.pack_start(&show, false, false, 0);
    }
    let close = gtk::Button::from_icon_name(Some("window-close-symbolic"), gtk::IconSize::Menu);
    close.set_relief(gtk::ReliefStyle::None);
    let s = shut.clone();
    close.connect_clicked(move |_| s());
    bar.pack_start(&close, false, false, 4);
    overlay.add_overlay(&bar);
    bar.show_all();
    glib::timeout_add_seconds_local_once(10, shut);
}

fn find_overlay(w: &gtk::Widget) -> Option<gtk::Overlay> {
    if let Some(o) = w.downcast_ref::<gtk::Overlay>() {
        return Some(o.clone());
    }
    w.downcast_ref::<gtk::Container>()?.children().iter().find_map(find_overlay)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_never_replaces_a_file() {
        let d = std::env::temp_dir().join(format!("wl-downloads-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let next = |n: &str| {
            let p = free_name(&d, n);
            assert_eq!(p.parent(), Some(&*d), "{n}");
            std::fs::write(&p, "x").unwrap();
            p.file_name().unwrap().to_string_lossy().into_owned()
        };
        assert_eq!([next("a.txt"), next("a.txt"), next("a.txt")], ["a.txt", "a (1).txt", "a (2).txt"]);
        assert_eq!([next("b.tar.gz"), next("b.tar.gz")], ["b.tar.gz", "b (1).tar.gz"]);
        assert_eq!([next(".rc"), next(".rc")], [".rc", ".rc (1)"]);
        assert_eq!([next("../../etc/passwd"), next(".."), next("")], ["passwd", "download", "download (1)"]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
