// Added by WolfLite to the pages in an add-on's own window, the one that opens under its
// button, before the page's own scripts.
(() => {
  if (location.protocol !== "chrome-extension:" || window !== top) return;
  const app = window.chrome.webview;   // now: some add-ons replace window.chrome later

  // To the engine this window is a tab. In other browsers it isn't, and add-ons ask: in a
  // tab, Proton Pass and Bitwarden fill the room there is instead of taking the size they want.
  for (const tabs of new Set([window.chrome.tabs, window.browser && window.browser.tabs])) {
    const none = (done) => (typeof done === "function" ? void setTimeout(done) : Promise.resolve());
    try { if (tabs) Object.defineProperty(tabs, "getCurrent", { value: none, configurable: true, enumerable: true, writable: true }); } catch (e) {}
  }

  // The window gets the size of its content, which is laid out as narrow as it can be, as
  // in other browsers.
  const start = () => {
    const h = document.documentElement, sheet = new CSSStyleSheet();
    // A size the add-on gives <html> counts. Anything else there, such as "100%", would be
    // a share of the window's own size, and that is what is to be found out.
    const open = { width: "min-content", "min-width": "0", "max-width": "800px", height: "auto" };
    const fit = () => {
      if (!document.adoptedStyleSheets.includes(sheet)) document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
      sheet.replaceSync("");
      const says = h.computedStyleMap(), ours = Object.keys(open).filter((k) => !/^[\d.]+px$/.test(String(says.get(k))));
      sheet.replaceSync(`:root:root:root { ${ours.map((k) => `${k}: ${open[k]} !important;`).join(" ")} outline: 1px solid rgba(128, 128, 128, .5) !important; outline-offset: -1px !important; }`);
    };
    let last = "";
    const tell = () => {
      const b = document.body, r = h.getBoundingClientRect(), s = b ? b.getBoundingClientRect() : r;
      const bar = Math.round(innerWidth - visualViewport.width);   // of a page that is too long and scrolls
      const w = Math.ceil(Math.max(r.width, s.width)) + bar, t = Math.ceil(Math.max(r.height, s.bottom, b ? b.scrollHeight : 0)), m = w + "x" + t;
      if (m !== last && w > 0 && t > 0) app.postMessage("size " + (last = m));
    };
    const both = () => { fit(); tell(); };
    // Its style sheets may come later, and a class on <html> may choose between sizes.
    window.addEventListener("load", both);
    document.addEventListener("load", both, true);
    new MutationObserver(both).observe(h, { attributes: true });
    window.addEventListener("resize", tell);
    new ResizeObserver(tell).observe(h);
    if (document.body) { new ResizeObserver(tell).observe(document.body); new MutationObserver(tell).observe(document.body, { childList: true, subtree: true, attributes: true, characterData: true }); }
    both();
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start); else start();
})();
