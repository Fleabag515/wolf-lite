// "Add to WolfLite" on an add-on's page at Mozilla's add-on site and in the Chrome Web
// Store. Both say you need another browser; this puts a button of ours at the bottom of
// the page. It only leads to WolfLite's own Add-ons page, which shows what the add-on may
// do and asks. The page itself can't add anything.
(function () {
  var host = location.hostname;
  if (window !== top || (host !== "addons.mozilla.org" && host !== "chromewebstore.google.com")) return;
  var P = window.WL_PORT, bar = null, shown = "";

  // The add-on this address is about, as WolfLite names it, or "".
  function idOf(path) {
    var m = host === "addons.mozilla.org" ? /\/addon\/([^\/]+)/.exec(path) : /\/detail\/(?:[^\/]+\/)?([a-p]{32})/.exec(path);
    if (!m) return "";
    try { return (host === "addons.mozilla.org" ? "firefox:" : "chrome:") + decodeURIComponent(m[1]); } catch (e) { return ""; }
  }
  function name() {
    var h = document.querySelector("h1");
    var t = ((h && h.childNodes[0] && h.childNodes[0].textContent) || (h && h.textContent) || "").trim();
    return t.length > 1 && t.length < 60 ? t : "This add-on";
  }
  function show() {
    var id = idOf(location.pathname);
    if (id === shown && (!id || (bar && bar.isConnected))) return;
    shown = id;
    if (bar) { bar.remove(); bar = null; }
    if (!id || !document.body) return;
    // In a closed shadow root, so the page's styles and scripts don't reach it.
    bar = document.createElement("div");
    bar.style.cssText = "all:initial;position:fixed;left:0;right:0;bottom:20px;z-index:2147483647;display:flex;justify-content:center;pointer-events:none";
    var root = bar.attachShadow({ mode: "closed" }), box = document.createElement("div"), text = document.createElement("span"), a = document.createElement("a");
    box.style.cssText = "pointer-events:auto;display:flex;align-items:center;gap:16px;max-width:calc(100vw - 32px);box-sizing:border-box;padding:10px 10px 10px 20px;border-radius:999px;background:#17191f;border:1px solid rgba(255,255,255,.14);box-shadow:0 12px 40px rgba(0,0,0,.35);font:500 14px/20px 'Segoe UI',system-ui,sans-serif;color:#eceef5";
    text.style.cssText = "overflow:hidden;text-overflow:ellipsis;white-space:nowrap";
    a.style.cssText = "flex:none;padding:8px 18px;border-radius:999px;background:#4d63dd;color:#fff;text-decoration:none;font-weight:600;cursor:pointer";
    text.textContent = name();
    a.textContent = "Add to WolfLite";
    a.href = "http://127.0.0.1:" + P + "/addons?add=" + encodeURIComponent(id);
    a.rel = "noreferrer";
    box.appendChild(text);
    box.appendChild(a);
    root.appendChild(box);
    document.body.appendChild(bar);
  }
  // Both sites go from page to page without loading a new one, and redraw what is on it.
  setInterval(show, 600);
  document.addEventListener("DOMContentLoaded", show);
})();
