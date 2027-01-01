#[path = "../pack.rs"]
mod pack;

fn main() {
    pack::pack(&[
        "assets/chrome.html", "assets/start.html", "assets/private.html", "assets/history.html", "assets/settings.html", "assets/about.html",
        "assets/bookmarks.html", "assets/import.html", "assets/addons.html", "assets/passwords.html", "assets/ui.css", "assets/icons.svg", "assets/suggest.js", "assets/api.js",
        "assets/addon-shim.js", "assets/addon-parts.js",
        "../../docs/brand/wolf-mark.svg",
    ]);
}
