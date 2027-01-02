// LiteWolf dim: softens overly bright pages.
// It lowers the brightness of light BACKGROUND colors (smoothly, more for whiter
// colors). Text colors are left alone, so text on a dimmed background gets slightly
// less contrast at high strengths (the Strength setting caps this). Images, video and
// canvas are left alone too, unless the user also turns on "Dim images and videos".
// Icons and drawings (<svg>) keep their colors, but the large light shapes of a big one
// are background: GitHub's home page draws its pale grid that way. Light divider lines
// (borders) on a dimmed background and the page's own scrollbar follow along, since they
// would otherwise be the brightest things left.
// Every change is made in one go, so the page switches in a single frame instead of
// in patches. A dimmed element follows the page: when the page recolors it (a state
// that ends, a class on a parent), its color is read again. Fully reversible.
(function () {
  if (window.__wlDim) return;
  var P = window.WL_PORT, ATTR = "data-wl-dim", ATTR_G = "data-wl-dim-g", ATTR_P = "data-wl-dim-p", sheet = null, pid = 0;
  // What is changed inline, each with the attribute that keeps the page's own inline value.
  var PROPS = { "background-color": ATTR, "background-image": ATTR_G, "fill": "data-wl-dim-f", "stroke": "data-wl-dim-s", "stop-color": "data-wl-dim-c" };
  var BORDERS = ["top", "right", "bottom", "left"].map(function (s) { PROPS["border-" + s + "-color"] = "data-wl-dim-b" + s.charAt(0); return "border-" + s + "-color"; });
  // Every element dimmed at some point keeps WATCH, so it can be checked again later.
  var WATCH = "data-wl-dim-w", pseudoIds = {};
  var MARKS = Object.keys(PROPS).map(function (p) { return "[" + PROPS[p] + "]"; }).concat("[" + ATTR_P + "]").join(",");
  var SVG_NS = "http://www.w3.org/2000/svg", BATCH = 300;
  var level = window.WL_DIM | 0, media = !!window.WL_DIM_MEDIA;
  // LiteWolf's own pages are already themed.
  if (location.protocol === "wolf:" || location.origin === "http://127.0.0.1:" + P) { window.__wlDim = function () {}; return; }
  var SKIP = { IMG: 1, VIDEO: 1, CANVAS: 1, PICTURE: 1, IFRAME: 1, SCRIPT: 1, STYLE: 1, NOSCRIPT: 1, SOURCE: 1, OBJECT: 1, EMBED: 1, HEAD: 1, META: 1, LINK: 1, TITLE: 1 };
  var obs = null, added = new Set(), changed = new Set(), stale = new Set(), frame = 0, surface = "";
  // Elements whose ::before and ::after are still to be looked at (see later()).
  var behind = new Set(), BUDGET = 5;

  // The browser reports most colors as rgb(), but on sites that mix colors or use the
  // newer formats as color(srgb 0.95 ...), oklch(), lab() and so on.
  var known = {}, knownCount = 0, pixel = null;
  function parse(c) {
    var m = /^rgba?\(([^)]+)\)$/.exec(c);
    if (m) {
      var p = m[1].split(/[ ,\/]+/).filter(Boolean).map(parseFloat);
      return p.length < 3 ? null : { r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1 };
    }
    if (!/^(color|oklch|oklab|lch|lab)\(/.test(c || "")) return null;
    if (!(c in known)) {
      if (++knownCount > 500) { known = {}; knownCount = 1; } // a color that is fading has a new value every frame
      known[c] = convert(c);
    }
    return known[c];
  }
  function convert(c) {
    var alpha = /\/\s*([\d.e+-]+)\s*\)$/.exec(c), a = alpha ? parseFloat(alpha[1]) : 1;
    var m = /^color\(srgb ([^\/)]+)/.exec(c);
    if (m) {
      var p = m[1].trim().split(/\s+/).map(function (v) { return Math.round(255 * Math.min(1, Math.max(0, parseFloat(v) || 0))); });
      return p.length < 3 ? null : { r: p[0], g: p[1], b: p[2], a: a };
    }
    // The rest: paint one pixel with it and read that back.
    try {
      if (!pixel) {
        var cv = document.createElement("canvas");
        cv.width = cv.height = 1;
        pixel = cv.getContext("2d", { willReadFrequently: true });
      }
      pixel.fillStyle = "#000";
      pixel.fillStyle = alpha ? c.slice(0, alpha.index) + ")" : c;
      pixel.fillRect(0, 0, 1, 1);
      var d = pixel.getImageData(0, 0, 1, 1).data;
      return { r: d[0], g: d[1], b: d[2], a: a };
    } catch (e) { return null; }
  }
  // Colours we cannot parse still count as painted unless transparent.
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
  // The dimmed version of a color, or null if it isn't light (or mostly see-through).
  function dimLight(css) {
    var c = parse(css);
    return c && c.a >= 0.5 && lum(c) >= 0.4 ? dimmed(c) : null;
  }
  function mark(el, prop, css) {
    el.setAttribute(PROPS[prop], el.style.getPropertyValue(prop));
    el.style.setProperty(prop, css, "important");
    el.setAttribute(WATCH, "");
  }
  // Takes our colors off one element again, leaving the page's own. (part: its ::before and
  // ::after keep theirs until later() gets to them)
  function unmark(el, part) {
    for (var prop in PROPS) {
      var o = el.getAttribute(PROPS[prop]);
      if (o === null) continue;
      if (o) el.style.setProperty(prop, o); else el.style.removeProperty(prop);
      el.removeAttribute(PROPS[prop]);
    }
    if (part !== true) el.removeAttribute(ATTR_P);
  }
  // A color that is still fading (the site's own transition) is read as the color it is
  // fading to. Taking our color off starts such a fade too, from our color to the
  // page's: read mid-fade, our own color would be dimmed a second time.
  // (part: "::before" or "::after", if it is about that)
  function settled(el, cs, prop, part) {
    var key = prop.replace(/-(\w)/g, function (m, l) { return l.toUpperCase(); }), c = cs[key];
    if (cs.transitionDuration === "0s" || !el.getAnimations) return c;
    el.getAnimations(part ? { subtree: true } : undefined).forEach(function (a) {
      if (a.effect && (a.effect.pseudoElement || "") !== (part || "")) return;
      var k = a.transitionProperty === prop && a.effect && a.effect.getKeyframes && a.effect.getKeyframes();
      if (k && k.length && k[k.length - 1][key]) c = k[k.length - 1][key];
    });
    return c;
  }
  // Pure CSS gradients (e.g. white "fade" overlays): dim each color stop.
  function dimGradient(g) {
    return g.replace(/\b(?:rgba?|color|oklch|oklab|lch|lab)\([^()]*\)/g, function (m) { var c = parse(m); return c ? dimmed(c) : m; });
  }
  function isGradient(bi) { return bi && bi.indexOf("gradient(") >= 0 && bi.indexOf("url(") < 0; }
  // ::before / ::after can't take inline styles, so they get attribute-keyed rules.
  function pseudoRules(el) {
    var out = [];
    ["::before", "::after"].forEach(function (ps) {
      var pc = getComputedStyle(el, ps);
      if (pc.content === "none" || pc.content === "normal") return;
      var css = "", c = dimLight(settled(el, pc, "background-color", ps)), bi = pc.backgroundImage;
      if (c) css += "background-color:" + c + "!important;";
      if (isGradient(bi) && dimGradient(bi) !== bi) css += "background-image:" + dimGradient(bi) + "!important;";
      if (css) out.push([ps, css]);
    });
    return out;
  }
  // Two passes, so the browser works out styles once and the page changes all at
  // once: plan() only reads, apply() only writes.
  function plan(el, jobs) {
    if (el.nodeType !== 1 || SKIP[el.tagName.toUpperCase()]) return;
    if (el.namespaceURI === SVG_NS) {
      // (what is inside an <svg> is looked at from its outermost <svg>)
      if (el.ownerSVGElement || el.tagName !== "svg") return;
      planSvg(el, jobs);
    }
    var cs = getComputedStyle(el), job = { el: el, set: {} }, c;
    if (!el.hasAttribute(ATTR) && (c = dimLight(settled(el, cs, "background-color")))) job.set["background-color"] = c;
    var bi = cs.backgroundImage;
    if (!el.hasAttribute(ATTR_G) && isGradient(bi)) {
      var g = dimGradient(bi);
      if (g !== bi) job.set["background-image"] = g;
    }
    if (cs.borderWidth && cs.borderWidth !== "0px" && el.namespaceURI !== SVG_NS) planBorders(el, cs, job.set);
    if (Object.keys(job.set).length) jobs.push(job);
  }
  function planPseudo(el, jobs) {
    if (el.nodeType !== 1 || SKIP[el.tagName.toUpperCase()] || isInnerSvg(el) || el.hasAttribute(ATTR_P)) return;
    var ps = pseudoRules(el);
    if (ps.length) jobs.push({ el: el, set: {}, pseudo: ps });
  }
  // Reading ::before and ::after is most of the work: the browser works out their styles for
  // every element, only to say that there are none. On YouTube, whose page grows by a
  // thousand elements at a time, that held up the scrolling for a tenth of a second and more.
  // So it is done for a few milliseconds a frame, and what is left waits for the next one.
  function later(jobs) {
    var end = Date.now() + BUDGET, some = [], i = 0;
    // (a part at a time: what is read after a change costs more, so first all ours come off)
    while (behind.size && (!i || Date.now() < end)) {
      some = [];
      i++;
      behind.forEach(function (el) { if (some.length < 50) { some.push(el); behind.delete(el); } });
      some = some.filter(function (el) { return el.isConnected; });
      some.forEach(function (el) { if (el.hasAttribute(ATTR_P)) el.removeAttribute(ATTR_P); });
      some.forEach(function (el) { planPseudo(el, jobs); });
    }
  }
  // Light lines between light parts. (A white outline on something dark is left alone, as text is.)
  function planBorders(el, cs, set) {
    BORDERS.forEach(function (prop) {
      if (el.hasAttribute(PROPS[prop]) || cs[prop.replace(/^border-(\w)(\w+)-color$/, function (m, a, b) { return "border" + a.toUpperCase() + b + "Width"; })] === "0px") return;
      var c = dimLight(settled(el, cs, prop));
      if (c && onLight(el)) set[prop] = c;
    });
  }
  // Is what is behind this element light? (the nearest background at or above it)
  function onLight(el) {
    for (; el && el.nodeType === 1; el = el.parentElement) {
      var c = parse(getComputedStyle(el).backgroundColor);
      if (c && c.a >= 0.5) return lum(c) >= 0.4;
    }
    return true;
  }
  // A big <svg>: the shapes that cover at least a quarter of it, their fill and their
  // lines (which would otherwise shine on a background that got darker), and the colors
  // of a gradient or pattern they are filled with.
  function planSvg(svg, jobs) {
    var box = svg.getBoundingClientRect(), area = box.width * box.height;
    if (box.width < 160 || box.height < 100 || area < 40000) return;
    var shapes = svg.querySelectorAll("rect,path,polygon,circle,ellipse");
    for (var i = 0; i < shapes.length && i < 400; i++) {
      var b = shapes[i].getBoundingClientRect();
      if (b.width * b.height * 4 >= area && !shapes[i].closest("defs,mask,clipPath,symbol,marker,pattern")) planPaint(shapes[i], ["fill", "stroke"], jobs);
    }
  }
  function planPaint(el, props, jobs) {
    var cs = getComputedStyle(el), job = { el: el, set: {} };
    if (cs.opacity < 0.5) return;
    props.forEach(function (prop) {
      if (el.hasAttribute(PROPS[prop]) || cs[prop + "Opacity"] < 0.5) return;
      var v = settled(el, cs, prop), ref = /^url\("?#([^")]+)"?\)/.exec(v), c = dimLight(v);
      if (c) job.set[prop] = c;
      else if (ref) planPaintServer(document.getElementById(ref[1]), jobs, 0);
    });
    if (Object.keys(job.set).length) jobs.push(job);
  }
  // A <linearGradient> or <radialGradient> (which can take its colors from another one), or a <pattern>.
  function planPaintServer(def, jobs, depth) {
    if (!def || depth > 3) return;
    if (def.tagName === "pattern") {
      [].slice.call(def.querySelectorAll("rect,path,polygon,circle,ellipse"), 0, 50).forEach(function (el) { planPaint(el, ["fill", "stroke"], jobs); });
      return;
    }
    var stops = def.querySelectorAll("stop"), from = def.getAttribute("href") || def.getAttribute("xlink:href") || "";
    [].forEach.call(stops, function (el) {
      var c = !el.hasAttribute(PROPS["stop-color"]) && dimLight(settled(el, getComputedStyle(el), "stop-color"));
      if (c) jobs.push({ el: el, set: { "stop-color": c } });
    });
    if (!stops.length && from.charAt(0) === "#") planPaintServer(document.getElementById(from.slice(1)), jobs, depth + 1);
  }
  function apply(jobs) {
    jobs.forEach(function (j) {
      var el = j.el;
      // checked again here: an element can be planned twice (inside two added nodes)
      for (var prop in j.set) if (!el.hasAttribute(PROPS[prop])) mark(el, prop, j.set[prop]);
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
  // Shown in its dark look: a page that has both looks says "light dark", and then it's
  // the system's setting that decides.
  function isDark(cs) {
    var s = cs.colorScheme || "";
    return /dark/.test(s) && (!/light/.test(s) || matchMedia("(prefers-color-scheme: dark)").matches);
  }
  // The page canvas is white when neither <html> nor <body> paints a background.
  function canvas() {
    var h = document.documentElement, b = document.body;
    if (!h || h.hasAttribute(ATTR)) return;
    var hs = getComputedStyle(h);
    if (isDark(hs)) return;
    if (!painted(settled(h, hs, "background-color")) && !(b && painted(settled(b, getComputedStyle(b), "background-color")))) mark(h, "background-color", dimmed({ r: 255, g: 255, b: 255, a: 1 }));
  }
  // The page's scrollbar, if it is the browser's plain one. A site that styled its own
  // (::-webkit-scrollbar, or scrollbar-color) keeps it: a scrollbar-color set here would
  // undo that. <body> sets it back to auto, so scrolling parts inside the page keep theirs.
  function scrollbar() {
    var st = document.getElementById("wl-dim-bar"), h = document.documentElement;
    if (st || !h || !document.body || !document.body.attachShadow) return;
    var cs = getComputedStyle(h), width = window.innerWidth - h.clientWidth;
    if (width <= 0 || cs.scrollbarColor !== "auto" || isDark(cs)) return;
    // How wide the plain one is: measured where the page's own styles don't reach.
    var probe = document.createElement("div"), box;
    probe.style.cssText = "all:initial!important;position:absolute!important;visibility:hidden!important";
    probe.id = "wl-probe";
    probe.attachShadow({ mode: "closed" }).appendChild(box = document.createElement("div"));
    box.style.cssText = "width:60px;height:60px;overflow:scroll";
    h.appendChild(probe);
    var plain = box.offsetWidth - box.clientWidth;
    probe.remove();
    if (Math.abs(plain - width) > 1) return;
    st = document.createElement("style");
    st.id = "wl-dim-bar";
    st.textContent = ":where(html) { scrollbar-color: rgb(125, 125, 125) " + dimmed({ r: 250, g: 250, b: 250, a: 1 }) + "; } :where(body) { scrollbar-color: auto; }";
    (document.head || h).appendChild(st);
  }
  // (pseudo: what to do with the ::before and ::after of each element)
  function planTree(root, jobs, pseudo) {
    var one = function (el) { plan(el, jobs); pseudo(el, jobs); };
    if (root.nodeType === 1) one(root);
    if (root.querySelectorAll) [].forEach.call(root.querySelectorAll("*"), one);
  }
  function putOff(el) { behind.add(el); }
  function scan(pseudo) { var jobs = []; planTree(document, jobs, pseudo); surface = pageColor(jobs); apply(jobs); }
  function isInnerSvg(el) { return el.namespaceURI === SVG_NS && !!el.ownerSVGElement; }
  function outerSvg(el) { while (el.ownerSVGElement) el = el.ownerSVGElement; return el; }
  // The backgrounds <html> and <body> will show once `jobs` are applied.
  function pageColor(jobs) {
    return [document.documentElement, document.body].map(function (e) {
      if (!e) return "";
      var css = settled(e, getComputedStyle(e), "background-color");
      jobs.forEach(function (j) { if (j.el === e && j.set["background-color"]) css = j.set["background-color"]; });
      var c = parse(css);
      return c ? [c.r, c.g, c.b, c.a].join() : css;
    }).join(";");
  }
  // New content and changed elements are handled once per frame, before it is drawn.
  // A change can recolor what is inside the element too (YouTube's seek bar is yellow
  // while its player has the class for an ad, and red again after), so whatever was
  // dimmed in there is checked again: our color comes off, the page's own is read, and
  // it is dimmed again or left alone. A few hundred a frame, so a big page stays smooth.
  function flush() {
    frame = 0;
    var jobs = [], batch = [], drawings = new Set();
    var root = changed.has(document.documentElement) || (document.body && changed.has(document.body));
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
    // (a shape is checked by checking the whole drawing it is in, once)
    var look = function (el) { if (isInnerSvg(el)) drawings.add(outerSvg(el)); else { plan(el, jobs); planPseudo(el, jobs); } };
    batch.forEach(look);
    changed.forEach(function (el) { if (el.isConnected) look(el); });
    added.forEach(function (n) {
      if (!n.isConnected) return;
      if (isInnerSvg(n)) drawings.add(outerSvg(n)); else planTree(n, jobs, putOff);
    });
    drawings.forEach(function (svg) { planSvg(svg, jobs); });
    changed.clear();
    added.clear();
    later(jobs);
    // The page's own background changed with a class or attribute on <html> or <body>: a
    // site switching between its dark and light looks, which recolors parts that weren't
    // light before too. So look at the whole page again.
    if (root && pageColor(jobs) !== surface) recheckSoon();
    apply(jobs);
    if (stale.size || behind.size) frame = requestAnimationFrame(flush);
  }
  // Styles that arrive after the page was scanned repaint elements that were already
  // checked, with no change to the elements themselves. GitHub, for one, loads a
  // stylesheet for each part of the page as it is needed, which left white patches.
  // So the whole page is checked again when a stylesheet loads or a <style> is added
  // or rewritten, what is already dimmed included. On big pages a check takes a
  // while, so they are spaced out. (A color still fading in is read as what it will be:
  // settled(). Switching the site's fades off for the check, as atOnce() does, made the
  // browser work out every style on the page twice: a quarter of a second on YouTube, which
  // adds such styles again and again while it loads.)
  var recheckQueued = false, lastCheck = 0, lastCheckMs = 0;
  function recheckSoon() {
    if (recheckQueued || !obs) return;
    recheckQueued = true;
    setTimeout(function () {
      requestAnimationFrame(function () {
        recheckQueued = false;
        if (!obs) return;
        var t0 = Date.now();
        [].forEach.call(document.querySelectorAll(MARKS), function (el) { unmark(el, true); });
        stale.clear();
        canvas();
        scan(putOff);
        scrollbar();
        if (!frame) frame = requestAnimationFrame(flush);
        lastCheck = Date.now();
        lastCheckMs = lastCheck - t0;
      });
    }, Math.max(0, lastCheck + Math.max(250, lastCheckMs * 4) - Date.now()));
  }
  // LiteWolf's own <style> elements (ids starting wl-) don't count.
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
          // not our own marks, not inline styles (ours change there on every check), and
          // inside a drawing only shapes we dimmed (sites animate thousands of others)
          var a = m.attributeName || "";
          // (and not what was set to what it already was: a third of all on YouTube)
          if (a !== "style" && a.indexOf("data-wl-") !== 0 && m.oldValue !== m.target.getAttribute(a) && (!isInnerSvg(m.target) || m.target.hasAttribute(WATCH))) changed.add(m.target);
        } else {
          if (isPageStyle(m.target)) restyled = true;
          m.addedNodes.forEach(function (n) { if (n.nodeType === 1) { added.add(n); if (isPageStyle(n)) restyled = true; } });
        }
      });
      if ((added.size || changed.size) && !frame) frame = requestAnimationFrame(flush);
      if (restyled) recheckSoon();
    });
    obs.observe(document.documentElement, { childList: true, subtree: true, attributes: true, attributeOldValue: true });
  }
  function restore() {
    if (obs) { obs.disconnect(); obs = null; }
    if (frame) { cancelAnimationFrame(frame); frame = 0; }
    added.clear();
    changed.clear();
    stale.clear();
    behind.clear();
    var m = document.getElementById("wl-dim-media");
    if (m) m.remove();
    [].forEach.call(document.querySelectorAll(MARKS), unmark);
    [].forEach.call(document.querySelectorAll("[" + WATCH + "]"), function (el) { el.removeAttribute(WATCH); });
    ["wl-dim-style", "wl-dim-bar"].forEach(function (id) { var st = document.getElementById(id); if (st) st.remove(); });
    sheet = null;
    pseudoIds = {};
  }
  function run() { mediaRule(); if (level > 0) { canvas(); scan(planPseudo); scrollbar(); watch(); } }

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
