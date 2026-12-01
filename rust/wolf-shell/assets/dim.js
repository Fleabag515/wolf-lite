// WolfLite dim: softens overly bright pages without touching media.
// It only lowers the brightness of light BACKGROUND colors (smoothly, more for
// whiter colors). Images, video, canvas and iframes are never modified, and text
// colors are left alone, so text on a dimmed background gets slightly less
// contrast at high strengths (the Strength setting caps this). Fully reversible.
(function () {
  if (window.__wlDim) return;
  var P = window.WL_PORT, ATTR = "data-wl-dim", ATTR_G = "data-wl-dim-g", ATTR_P = "data-wl-dim-p", sheet = null, pid = 0, level = window.WL_DIM | 0;
  // WolfLite's own pages are already themed.
  if (location.origin === "http://127.0.0.1:" + P) { window.__wlDim = function () {}; return; }
  var SKIP = { IMG: 1, VIDEO: 1, CANVAS: 1, PICTURE: 1, IFRAME: 1, SVG: 1, SCRIPT: 1, STYLE: 1, NOSCRIPT: 1, SOURCE: 1, OBJECT: 1, EMBED: 1, HEAD: 1, META: 1, LINK: 1, TITLE: 1 };
  var obs = null, pending = new Set(), timer = 0;

  function parse(c) {
    var m = /^rgba?\(([^)]+)\)$/.exec(c);
    if (!m) return null;
    var p = m[1].split(/[ ,\/]+/).filter(Boolean).map(parseFloat);
    return p.length < 3 ? null : { r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1 };
  }
  // Colours we cannot parse (oklch(), color(), named) still count as painted unless transparent.
  function painted(s) {
    var c = parse(s);
    if (c) return c.a >= 0.5;
    return !!s && s !== "transparent" && !/^rgba\(\s*0\s*,\s*0\s*,\s*0\s*,\s*0\s*\)$/.test(s);
  }
  function lum(c) { return (0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b) / 255; }
  function smooth(x) { x = Math.min(1, Math.max(0, (x - 0.4) / 0.5)); return x * x * (3 - 2 * x); }
  function dimmed(c) {
    var k = 1 - (level / 100) * smooth(lum(c));
    return "rgba(" + Math.round(c.r * k) + "," + Math.round(c.g * k) + "," + Math.round(c.b * k) + "," + c.a + ")";
  }
  function mark(el, css) {
    el.setAttribute(ATTR, el.style.getPropertyValue("background-color"));
    el.style.setProperty("background-color", css, "important");
  }
  // Pure CSS gradients (e.g. white "fade" overlays): dim each color stop.
  function dimGradient(g) {
    return g.replace(/rgba?\([^)]*\)/g, function (m) { var c = parse(m); return c ? dimmed(c) : m; });
  }
  function isGradient(bi) { return bi && bi.indexOf("gradient(") >= 0 && bi.indexOf("url(") < 0; }
  // ::before / ::after can't take inline styles, so they get attribute-keyed rules.
  function pseudo(el) {
    ["::before", "::after"].forEach(function (ps) {
      var pc = getComputedStyle(el, ps);
      if (pc.content === "none" || pc.content === "normal") return;
      var css = "", c = parse(pc.backgroundColor), bi = pc.backgroundImage;
      if (c && c.a >= 0.5 && lum(c) >= 0.4) css += "background-color:" + dimmed(c) + "!important;";
      if (isGradient(bi) && dimGradient(bi) !== bi) css += "background-image:" + dimGradient(bi) + "!important;";
      if (!css) return;
      if (!sheet) {
        var st = document.createElement("style");
        st.id = "wl-dim-style";
        (document.head || document.documentElement).appendChild(st);
        sheet = st.sheet;
      }
      var id = el.getAttribute(ATTR_P);
      if (!id) { id = String(++pid); el.setAttribute(ATTR_P, id); }
      try { sheet.insertRule("[" + ATTR_P + '="' + id + '"]' + ps + "{" + css + "}", sheet.cssRules.length); } catch (e) {}
    });
  }
  function gradient(el, g) {
    var out = dimGradient(g);
    if (out === g) return;
    el.setAttribute(ATTR_G, el.style.getPropertyValue("background-image"));
    el.style.setProperty("background-image", out, "important");
  }
  function one(el) {
    if (el.nodeType !== 1 || SKIP[el.tagName.toUpperCase()]) return;
    var cs = getComputedStyle(el);
    if (!el.hasAttribute(ATTR)) {
      var c = parse(cs.backgroundColor);
      if (c && c.a >= 0.5 && lum(c) >= 0.4) mark(el, dimmed(c));
    }
    var bi = cs.backgroundImage;
    if (!el.hasAttribute(ATTR_G) && isGradient(bi)) gradient(el, bi);
    if (!el.hasAttribute(ATTR_P)) pseudo(el);
  }
  // The page canvas is white when neither <html> nor <body> paints a background.
  function canvas() {
    var h = document.documentElement, b = document.body;
    if (!h || h.hasAttribute(ATTR)) return;
    var hs = getComputedStyle(h);
    if ((hs.colorScheme || "").indexOf("dark") >= 0) return;
    if (!painted(hs.backgroundColor) && !(b && painted(getComputedStyle(b).backgroundColor))) mark(h, dimmed({ r: 255, g: 255, b: 255, a: 1 }));
  }
  function scan(root) {
    var list = (root.nodeType === 1 ? [root] : []).concat([].slice.call(root.querySelectorAll ? root.querySelectorAll("*") : []));
    var i = 0, idle = window.requestIdleCallback || function (f) { return setTimeout(f, 16); };
    (function step() {
      for (var end = Math.min(i + 400, list.length); i < end; i++) one(list[i]);
      if (i < list.length) idle(step);
    })();
  }
  function flush() {
    timer = 0;
    pending.forEach(function (n) { if (n.isConnected) scan(n); });
    pending.clear();
  }
  function watch() {
    if (obs || !document.documentElement) return;
    obs = new MutationObserver(function (muts) {
      muts.forEach(function (m) {
        if (m.type === "attributes") one(m.target);
        else m.addedNodes.forEach(function (n) { if (n.nodeType === 1) pending.add(n); });
      });
      if (pending.size && !timer) timer = setTimeout(flush, 150);
    });
    obs.observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ["class"] });
  }
  function restore() {
    if (obs) { obs.disconnect(); obs = null; }
    pending.clear();
    [].forEach.call(document.querySelectorAll("[" + ATTR + "]"), function (el) {
      var o = el.getAttribute(ATTR);
      if (o) el.style.setProperty("background-color", o); else el.style.removeProperty("background-color");
      el.removeAttribute(ATTR);
    });
    var st = document.getElementById("wl-dim-style");
    if (st) st.remove();
    sheet = null;
    [].forEach.call(document.querySelectorAll("[" + ATTR_P + "]"), function (el) { el.removeAttribute(ATTR_P); });
    [].forEach.call(document.querySelectorAll("[" + ATTR_G + "]"), function (el) {
      var o = el.getAttribute(ATTR_G);
      if (o) el.style.setProperty("background-image", o); else el.style.removeProperty("background-image");
      el.removeAttribute(ATTR_G);
    });
  }
  function run() { if (level > 0) { canvas(); scan(document); watch(); } }

  window.__wlDim = function (l) { level = l | 0; restore(); run(); };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", run); else run();
  window.addEventListener("load", function () { if (level > 0) { canvas(); scan(document); } });
})();
