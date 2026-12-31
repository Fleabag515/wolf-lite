// Tells the shell which icon the page declares, for its tab. What of that is loaded is decided
// in wl-demo/src/tab_icon.rs, so nothing here has to be relied on.
//
// Linux: the shell runs this in the tab's page as soon as that begins to load, in a script world
// of its own, out of the page's reach. Windows: it comes before the page's own scripts, and a
// page could speak for itself (about nothing but its own icon).
(function () {
  if (window.top !== window || !/^https?:$/.test(location.protocol)) return;
  var wk = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.wlIcon, to = wk || (window.chrome && window.chrome.webview);
  if (!to) return;
  // (Linux, after going back to a page that was kept: this is running there already. An element
  // of the page can have the same name.)
  if (wk && typeof window.wlIconAgain === "function") return window.wlIconAgain();
  var send = to.postMessage.bind(to), last = null, timer = 0, left = 3, at = performance.now();

  // Smaller is better. A drawing fits any size, then what is nearest to 32 px.
  function score(l) {
    if (/svg/i.test(l.type) || /^[^?#]*\.svg([?#]|$)/i.test(l.href) || /^data:image\/svg/i.test(l.href)) return -1;
    var sizes = (l.getAttribute("sizes") || "").match(/\d+/g);
    return sizes ? Math.min.apply(null, sizes.slice(0, 40).map(function (n) { return Math.abs(n - 32); })) : 16;
  }
  // What would be refused anyway must not stand in the way of the next best.
  function usable(l) {
    var u = l.href, data = /^data:image\/(png|jpeg|gif|webp|x-icon|svg\+xml)[;,]/i.test(u);
    if (!data && !(/^https:/.test(u) || (/^http:/.test(u) && location.protocol === "http:"))) return false;
    return u.length <= (data ? 102400 : 2048) && (!l.media || window.matchMedia(l.media).matches);
  }
  // The best one, and on a second line the next best, in case that one isn't there.
  function pick() {
    var found = [];
    document.querySelectorAll("link[rel][href]").forEach(function (l) {
      if (l.rel.toLowerCase().split(/\s+/).indexOf("icon") < 0) return;
      eyes.observe(l, LINK);   // (it may be anywhere)
      if (usable(l)) found.unshift({ href: l.href, score: score(l) });   // (of equals, the last one)
    });
    found.sort(function (a, b) { return a.score - b.score; });
    var best = found.length ? found[0].href : "", next = found.filter(function (f) { return f.href !== best; })[0];
    return next && best.length + next.href.length <= 102400 ? best + "\n" + next.href : best;
  }
  // How many changes may be reported at once: three, and one more every 5 s.
  function refill() {
    var t = performance.now();
    left = Math.min(3, left + (t - at) / 5000);
    at = t;
  }
  function say(changed) {
    clearTimeout(timer);
    timer = 0;
    var icon = pick();
    if (changed && icon === last) return;
    if (changed) { refill(); left--; }
    last = icon;
    send("wlicon" + location.origin + "\n" + icon);
  }
  function now() { say(false); }
  // A page may change its icon as often as it likes. It is looked at now and then, and always
  // once more after the last change.
  function soon() {
    if (timer) return;
    refill();
    timer = setTimeout(say, Math.max(300, (1 - left) * 5000), true);
  }

  var LINK = { attributes: true, attributeFilter: ["href", "rel", "sizes", "type", "media"] };
  var eyes = new MutationObserver(function () { watch(); soon(); });
  // All that is in the head, and what is put right into the body. (All of the body would be much
  // to look at.) A page can also put another head or body in place of these.
  function watch() {
    if (document.head) eyes.observe(document.head, { childList: true, subtree: true, attributes: true, attributeFilter: LINK.attributeFilter });
    [document.documentElement, document.body].forEach(function (e) { if (e) eyes.observe(e, { childList: true }); });
  }
  function begin() {
    now();
    watch();
  }
  if (wk) window.wlIconAgain = now;
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", begin); else begin();
  window.addEventListener("load", now);
  window.addEventListener("pageshow", now);
})();
