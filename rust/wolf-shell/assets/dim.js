// WolfLite dim: softens overly bright pages.
// It lowers the brightness of light BACKGROUND colors (smoothly, more for whiter
// colors). Text colors are left alone, so text on a dimmed background gets slightly
// less contrast at high strengths (the Strength setting caps this). Images, video and
// canvas are left alone too, unless the user also turns on "Dim images and videos".
// Every change is made in one go, so the page switches in a single frame instead of
// in patches. A dimmed element follows the page: when the page recolors it (a state
// that ends, a class on a parent), its color is read again. Fully reversible.
(function () {
  if (window.__wlDim) return;
  var P = window.WL_PORT, ATTR = "data-wl-dim", ATTR_G = "data-wl-dim-g", ATTR_P = "data-wl-dim-p", sheet = null, pid = 0;
  // Every element dimmed at some point keeps WATCH, so it can be checked again later.
  var WATCH = "data-wl-dim-w", MARKS = "[" + ATTR + "],[" + ATTR_G + "],[" + ATTR_P + "]", pseudoIds = {};
  var SVG_NS = "http://www.w3.org/2000/svg", BATCH = 300;
  var level = window.WL_DIM | 0, media = !!window.WL_DIM_MEDIA;
  // WolfLite's own pages are already themed.
  if (location.origin === "http://127.0.0.1:" + P) { window.__wlDim = function () {}; return; }
  var SKIP = { IMG: 1, VIDEO: 1, CANVAS: 1, PICTURE: 1, IFRAME: 1, SVG: 1, SCRIPT: 1, STYLE: 1, NOSCRIPT: 1, SOURCE: 1, OBJECT: 1, EMBED: 1, HEAD: 1, META: 1, LINK: 1, TITLE: 1 };
  var obs = null, added = new Set(), changed = new Set(), stale = new Set(), frame = 0;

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
    el.setAttribute(WATCH, "");
  }
  // Takes our colors off one element again, leaving the page's own.
  function unmark(el) {
    var o = el.getAttribute(ATTR);
    if (o !== null) {
      if (o) el.style.setProperty("background-color", o); else el.style.removeProperty("background-color");
      el.removeAttribute(ATTR);
    }
    o = el.getAttribute(ATTR_G);
    if (o !== null) {
      if (o) el.style.setProperty("background-image", o); else el.style.removeProperty("background-image");
      el.removeAttribute(ATTR_G);
    }
    el.removeAttribute(ATTR_P);
  }
  // A background that is still fading (the site's own transition) is read as the color
  // it is fading to. Taking our color off starts such a fade too, from our color to the
  // page's: read mid-fade, our own color would be dimmed a second time.
  function settled(el, cs) {
    var c = cs.backgroundColor;
    if (cs.transitionDuration === "0s" || !el.getAnimations) return c;
    el.getAnimations().forEach(function (a) {
      var k = a.transitionProperty === "background-color" && a.effect && a.effect.getKeyframes && a.effect.getKeyframes();
      if (k && k.length && k[k.length - 1].backgroundColor) c = k[k.length - 1].backgroundColor;
    });
    return c;
  }
  // Pure CSS gradients (e.g. white "fade" overlays): dim each color stop.
  function dimGradient(g) {
    return g.replace(/rgba?\([^)]*\)/g, function (m) { var c = parse(m); return c ? dimmed(c) : m; });
  }
  function isGradient(bi) { return bi && bi.indexOf("gradient(") >= 0 && bi.indexOf("url(") < 0; }
  // ::before / ::after can't take inline styles, so they get attribute-keyed rules.
  function pseudoRules(el) {
    var out = [];
    ["::before", "::after"].forEach(function (ps) {
      var pc = getComputedStyle(el, ps);
      if (pc.content === "none" || pc.content === "normal") return;
      var css = "", c = parse(pc.backgroundColor), bi = pc.backgroundImage;
      if (c && c.a >= 0.5 && lum(c) >= 0.4) css += "background-color:" + dimmed(c) + "!important;";
      if (isGradient(bi) && dimGradient(bi) !== bi) css += "background-image:" + dimGradient(bi) + "!important;";
      if (css) out.push([ps, css]);
    });
    return out;
  }
  // Two passes, so the browser works out styles once and the page changes all at
  // once: plan() only reads, apply() only writes.
  function plan(el, jobs) {
    // (backgrounds don't apply inside an <svg>, and sites draw thousands of icon paths)
    if (el.nodeType !== 1 || el.namespaceURI === SVG_NS || SKIP[el.tagName.toUpperCase()]) return;
    var cs = getComputedStyle(el), job = { el: el };
    if (!el.hasAttribute(ATTR)) {
      var c = parse(settled(el, cs));
      if (c && c.a >= 0.5 && lum(c) >= 0.4) job.bg = dimmed(c);
    }
    var bi = cs.backgroundImage;
    if (!el.hasAttribute(ATTR_G) && isGradient(bi)) {
      var g = dimGradient(bi);
      if (g !== bi) job.grad = g;
    }
    if (!el.hasAttribute(ATTR_P)) {
      var ps = pseudoRules(el);
      if (ps.length) job.pseudo = ps;
    }
    if (job.bg || job.grad || job.pseudo) jobs.push(job);
  }
  function apply(jobs) {
    jobs.forEach(function (j) {
      var el = j.el;
      // checked again here: an element can be planned twice (inside two added nodes)
      if (j.bg && !el.hasAttribute(ATTR)) mark(el, j.bg);
      if (j.grad && !el.hasAttribute(ATTR_G)) {
        el.setAttribute(ATTR_G, el.style.getPropertyValue("background-image"));
        el.style.setProperty("background-image", j.grad, "important");
        el.setAttribute(WATCH, "");
      }
      if (j.pseudo && !el.hasAttribute(ATTR_P)) {
        if (!sheet) {
          var st = document.createElement("style");
          st.id = "wl-dim-style";
          (document.head || document.documentElement).appendChild(st);
          sheet = st.sheet;
        }
        // One rule per look, shared by every element with that look, so checking an
        // element again never adds a rule.
        var key = j.pseudo.map(function (r) { return r[0] + "{" + r[1] + "}"; }).join(""), id = pseudoIds[key];
        if (!id) {
          id = pseudoIds[key] = String(++pid);
          j.pseudo.forEach(function (r) {
            try { sheet.insertRule("[" + ATTR_P + '="' + id + '"]' + r[0] + "{" + r[1] + "}", sheet.cssRules.length); } catch (e) {}
          });
        }
        el.setAttribute(ATTR_P, id);
        el.setAttribute(WATCH, "");
      }
    });
  }
  // Optional: images, video and canvas get a plain brightness filter at the same strength.
  function mediaRule() {
    var st = document.getElementById("wl-dim-media");
    if (!(level > 0 && media)) { if (st) st.remove(); return; }
    if (!st) {
      var parent = document.head || document.documentElement;
      if (!parent) return; // too early; run() adds it at DOMContentLoaded
      st = document.createElement("style");
      st.id = "wl-dim-media";
      parent.appendChild(st);
    }
    st.textContent = "img, video, canvas { filter: brightness(" + (1 - level / 100).toFixed(2) + ") !important; }";
  }
  // The page canvas is white when neither <html> nor <body> paints a background.
  function canvas() {
    var h = document.documentElement, b = document.body;
    if (!h || h.hasAttribute(ATTR)) return;
    var hs = getComputedStyle(h);
    if ((hs.colorScheme || "").indexOf("dark") >= 0) return;
    if (!painted(hs.backgroundColor) && !(b && painted(getComputedStyle(b).backgroundColor))) mark(h, dimmed({ r: 255, g: 255, b: 255, a: 1 }));
  }
  function planTree(root, jobs) {
    if (root.nodeType === 1) plan(root, jobs);
    if (root.querySelectorAll) [].forEach.call(root.querySelectorAll("*"), function (el) { plan(el, jobs); });
  }
  function scan(root) { var jobs = []; planTree(root, jobs); apply(jobs); }
  // New content and changed elements are handled once per frame, before it is drawn.
  // A change can recolor what is inside the element too (YouTube's seek bar is yellow
  // while its player has the class for an ad, and red again after), so whatever was
  // dimmed in there is checked again: our color comes off, the page's own is read, and
  // it is dimmed again or left alone. A few hundred a frame, so a big page stays smooth.
  function flush() {
    frame = 0;
    var jobs = [], batch = [];
    changed.forEach(function (el) {
      if (!el.isConnected) return;
      if (el.hasAttribute(WATCH)) stale.add(el);
      if (el.querySelectorAll) [].forEach.call(el.querySelectorAll("[" + WATCH + "]"), function (d) { stale.add(d); });
    });
    stale.forEach(function (el) {
      if (batch.length >= BATCH) return;
      stale.delete(el);
      if (el.isConnected) batch.push(el);
    });
    batch.forEach(unmark);
    if (batch.indexOf(document.documentElement) >= 0) canvas();
    batch.forEach(function (el) { plan(el, jobs); });
    changed.forEach(function (el) { if (el.isConnected) plan(el, jobs); });
    added.forEach(function (n) { if (n.isConnected) planTree(n, jobs); });
    changed.clear();
    added.clear();
    apply(jobs);
    if (stale.size) frame = requestAnimationFrame(flush);
  }
  // Styles that arrive after the page was scanned repaint elements that were already
  // checked, with no change to the elements themselves. GitHub, for one, loads a
  // stylesheet for each part of the page as it is needed, which left white patches.
  // So the whole page is checked again when a stylesheet loads or a <style> is added
  // or rewritten, what is already dimmed included. On big pages a check takes a
  // while, so they are spaced out. The site's own fades are paused for the check: a
  // color still fading in would read as see-through and be skipped.
  var recheckQueued = false, lastCheck = 0, lastCheckMs = 0;
  function recheckSoon() {
    if (recheckQueued || !obs) return;
    recheckQueued = true;
    setTimeout(function () {
      requestAnimationFrame(function () {
        recheckQueued = false;
        if (!obs) return;
        var t0 = Date.now();
        atOnce(function () {
          [].forEach.call(document.querySelectorAll(MARKS), unmark);
          stale.clear();
          canvas();
          scan(document);
        });
        lastCheck = Date.now();
        lastCheckMs = lastCheck - t0;
      });
    }, Math.max(0, lastCheck + Math.max(250, lastCheckMs * 4) - Date.now()));
  }
  // WolfLite's own <style> elements (ids starting wl-) don't count.
  function isPageStyle(n) { return n.nodeType === 1 && n.tagName === "STYLE" && String(n.id || "").indexOf("wl-") !== 0; }
  document.addEventListener("load", function (e) {
    var t = e.target;
    if (t && t.tagName === "LINK" && /stylesheet/i.test(t.rel || "")) recheckSoon();
  }, true);
  function watch() {
    if (obs || !document.documentElement) return;
    obs = new MutationObserver(function (muts) {
      var restyled = false;
      muts.forEach(function (m) {
        if (m.type === "attributes") {
          // not our own marks, and not inline styles (ours change there on every check)
          var a = m.attributeName || "";
          if (a !== "style" && a.indexOf("data-wl-") !== 0 && m.target.namespaceURI !== SVG_NS) changed.add(m.target);
        } else {
          if (isPageStyle(m.target)) restyled = true;
          m.addedNodes.forEach(function (n) { if (n.nodeType === 1) { added.add(n); if (isPageStyle(n)) restyled = true; } });
        }
      });
      if ((added.size || changed.size) && !frame) frame = requestAnimationFrame(flush);
      if (restyled) recheckSoon();
    });
    obs.observe(document.documentElement, { childList: true, subtree: true, attributes: true });
  }
  function restore() {
    if (obs) { obs.disconnect(); obs = null; }
    if (frame) { cancelAnimationFrame(frame); frame = 0; }
    added.clear();
    changed.clear();
    stale.clear();
    var m = document.getElementById("wl-dim-media");
    if (m) m.remove();
    [].forEach.call(document.querySelectorAll(MARKS), unmark);
    [].forEach.call(document.querySelectorAll("[" + WATCH + "]"), function (el) { el.removeAttribute(WATCH); });
    var st = document.getElementById("wl-dim-style");
    if (st) st.remove();
    sheet = null;
    pseudoIds = {};
  }
  function run() { mediaRule(); if (level > 0) { canvas(); scan(document); watch(); } }

  // Some sites ease their own background changes (transition: background-color ...),
  // which would make those parts fade in after the rest. Transitions are off for the
  // one moment of the switch, so everything changes together.
  function atOnce(fn) {
    var parent = document.head || document.documentElement, st = null;
    if (parent) {
      st = document.createElement("style");
      st.id = "wl-still";
      st.textContent = "*, *::before, *::after { transition: none !important; }";
      parent.appendChild(st);
    }
    fn();
    if (st) {
      if (document.body) void document.body.offsetWidth; // apply the new colors while transitions are off
      st.remove();
    }
  }
  // Turning on, off, or changing strength: undo and redo in the same task, so no frame
  // is drawn in between.
  window.__wlDim = function (l, m) {
    level = l | 0;
    if (m !== undefined) media = !!m;
    atOnce(function () { restore(); run(); });
  };
  mediaRule(); // images can be dimmed from the very first paint
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", run); else run();
  window.addEventListener("load", recheckSoon);
})();
