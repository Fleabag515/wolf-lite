// WolfLite dim: softens overly bright pages.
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
// It runs in frames too, and looks inside web components (open shadow DOM). What is being
// edited (contenteditable) is never touched: it is saved or sent as it is in the page.
(function () {
  if (window.__wlDim) {
    if (window.__wlDim.doc === document) return;
    if (window.__wlDim.stop) window.__wlDim.stop();
  }
  var P = window.WL_PORT, ATTR = "data-wl-dim", ATTR_G = "data-wl-dim-g", ATTR_P = "data-wl-dim-p", FIELD = "data-wl-dim-e", pid = 0;
  // What is changed inline, each with the attribute that says so on the element. (It has the
  // page's own inline value, for a copy the page makes of the element. For the element itself
  // `marks` has it: the page can't write there.)
  var PROPS = { "background-color": ATTR, "background-image": ATTR_G, "fill": "data-wl-dim-f", "stroke": "data-wl-dim-s", "stop-color": "data-wl-dim-c", "box-shadow": "data-wl-dim-h", "filter": "data-wl-dim-m" };
  var BORDERS = ["top", "right", "bottom", "left"].map(function (s) { PROPS["border-" + s + "-color"] = "data-wl-dim-b" + s.charAt(0); return "border-" + s + "-color"; });
  function camel(p) { return p.replace(/-(\w)/g, function (m, l) { return l.toUpperCase(); }); }
  var CAMEL = {}, WIDTHS = BORDERS.map(function (p) { return camel(p.replace("color", "width")); });
  Object.keys(PROPS).forEach(function (p) { CAMEL[p] = camel(p); });
  // Every element dimmed at some point keeps WATCH, so it can be checked again later.
  var WATCH = "data-wl-dim-w", pseudoIds = {};
  var WATCHED = "[" + WATCH + "]", STILL = "data-wl-dim-t";
  var SVG_NS = "http://www.w3.org/2000/svg", HTML_NS = "http://www.w3.org/1999/xhtml", BATCH = 300, SMALL = 100;
  var level = window.WL_DIM | 0, media = !!window.WL_DIM_MEDIA;
  var shell = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.wlDim;
  // WolfLite's own pages are already themed.
  if (location.protocol === "wolf:" || String(window.origin).indexOf("wolf:") === 0 || location.origin === "http://127.0.0.1:" + P) { window.__wlDim = function () {}; return; }
  var SKIP = { IMG: 1, VIDEO: 1, CANVAS: 1, PICTURE: 1, SCRIPT: 1, STYLE: 1, NOSCRIPT: 1, SOURCE: 1, OBJECT: 1, EMBED: 1, HEAD: 1, META: 1, LINK: 1, TITLE: 1 };
  var MEDIA = { IMG: 1, VIDEO: 1, CANVAS: 1 };
  // In a frame nothing is painted behind the page: what the frame is on shows through.
  var framed = window.parent !== window;
  // (kept from the start: a page can have a variable named "parent")
  var parentIs = getter(window, "parent"), above = window.parent;
  // To be looked at in the next frame: `added` with all that is in it, `changed` too (true: only
  // a part of it, as it changes all the time), and `alone` without what is in it.
  var obs = null, added = new Set(), changed = new Map(), alone = new Set(), stale = new Set(), frame = 0, surface = null;

  // A form with a field named "style" answers with that field when asked for its style.
  function getter(o, name) { var d = o && Object.getOwnPropertyDescriptor(o, name); return d && d.get; }
  function proto(c) { return window[c] && window[c].prototype; }
  var styleIs = getter(proto("HTMLElement"), "style"), parentElementIs = getter(proto("Node"), "parentElement"), parentNodeIs = getter(proto("Node"), "parentNode");
  function isForm(el) { return !!window.HTMLFormElement && el instanceof window.HTMLFormElement; }
  function inline(el) { return styleIs && isForm(el) ? styleIs.call(el) : el.style; }
  // One with a field named like something else that is needed here is left as it is.
  var NEEDED = "getAttribute setAttribute hasAttribute removeAttribute querySelectorAll getElementsByTagName closest matches getAnimations nodeType tagName localName namespaceURI ownerSVGElement shadowRoot children isConnected".split(" ");
  var odd = new WeakSet();
  function isOdd(el) { return odd.has(el) || isForm(el) && NEEDED.some(function (n) { return el[n] instanceof window.Element || el[n] instanceof window.NodeList; }); }
  // Runs fn for an element. If that fails, the element is left alone from then on.
  function careful(el, fn) { if (isOdd(el)) return; try { fn(el); } catch (e) { odd.add(el); } }

  // The document and every shadow root seen in it. Our own rules are put into each as an
  // adopted stylesheet: a <style> doesn't reach into a shadow root, and a site's
  // Content-Security-Policy may refuse one.
  var roots = new Set([document]), sheets = {};
  function css(name, text) {
    if (!sheets[name]) {
      if (!text) return;
      sheets[name] = new CSSStyleSheet();
      roots.forEach(adopt);
    }
    sheets[name].replaceSync(text);
  }
  function adopt(root) {
    var has = [].slice.call(root.adoptedStyleSheets), missing = Object.keys(sheets).map(function (n) { return sheets[n]; }).filter(function (s) { return has.indexOf(s) < 0; });
    try { if (missing.length) root.adoptedStyleSheets = has.concat(missing); } catch (e) {} // (it was moved to another document)
  }
  function enter(root) {
    if (roots.has(root)) return;
    roots.add(root);
    adopt(root);
    if (obs) obs.observe(root, WHAT);
    root.addEventListener("animationend", animated, { capture: true, passive: true }); // (isn't told outside)
    // (so that a change around the component is followed into it)
    if (!root.host.isContentEditable) root.host.setAttribute(WATCH, "");
  }
  // Lets go of the components that the page has taken out. (One that comes back is new content.)
  var pruning = 0;
  function prune() {
    pruning = 0;
    roots.forEach(function (r) { if (r.host && (!r.host.isConnected || r.host.ownerDocument !== document)) roots.delete(r); });
  }
  // querySelectorAll, as an array. WebKitGTK never lets go of a document in which that found
  // something, not even when its frame is gone, so frames there are searched without it.
  function find(root, q) {
    function safe(n) { return isForm(n) ? window.Element.prototype : n; } // (a field can have such a name)
    if (!shell || !framed) return [].slice.call(safe(root).querySelectorAll.call(root, q));
    var tops = root.host ? [].slice.call(root.children) : [root], found = [];
    tops.forEach(function (t) {
      if (root.host) found.push(t);
      [].forEach.call(safe(t).getElementsByTagName.call(t, "*"), function (e) { found.push(e); });
    });
    return q === "*" ? found : found.filter(function (e) { return window.Element.prototype.matches.call(e, q); });
  }
  // Everything that matches, in shadow roots too.
  function all(q) {
    var found = [];
    roots.forEach(function (r) { find(r, q).forEach(function (e) { found.push(e); }); });
    return found;
  }
  // Calls fn for `root` and everything in it. A component that isn't defined yet is looked at
  // when it is: it can get its shadow root then, which doesn't count as a change of the page.
  var awaited = {};
  function each(root, fn) {
    function visit(el) {
      fn(el);
      if (el.shadowRoot) { enter(el.shadowRoot); each(el.shadowRoot, fn); return; }
      var name = el.localName;
      if (!name || name.indexOf("-") < 0 || awaited[name] || !window.customElements || customElements.get(name)) return;
      awaited[name] = 1;
      customElements.whenDefined(name).then(function () {
        if (obs) { all(name).forEach(function (e) { added.add(e); }); soon(); }
      }).catch(function () {});
    }
    if (root.nodeType === 1) visit(root);
    if (root.querySelectorAll) find(root, "*").forEach(visit);
  }
  function up(el) {
    if (!parentElementIs) return el.parentElement;
    return parentElementIs.call(el) || (parentNodeIs.call(el) || {}).host || null;
  }

  // The browser reports most colors as rgb(), but on sites that mix colors or use the
  // newer formats as color(srgb 0.95 ...), oklch(), lab() and so on.
  var known = {}, knownCount = 0, pixel = null;
  function parse(c) {
    var k = known[c];
    if (k !== undefined) return k;
    if (++knownCount > 500) { known = {}; knownCount = 1; } // a color that is fading has a new value every frame
    return known[c] = convert(c);
  }
  function convert(c) {
    var rgb = /^rgba?\(([^)]+)\)$/.exec(c);
    if (rgb) {
      var q = rgb[1].split(/[ ,\/]+/).filter(Boolean).map(parseFloat);
      return q.length < 3 ? null : { r: q[0], g: q[1], b: q[2], a: q.length > 3 ? q[3] : 1 };
    }
    if (!/^(color|oklch|oklab|lch|lab)\(/.test(c || "")) return null;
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
  // The page's own inline value. One set with var() in a shorthand (background: var(--card))
  // can only be read, and put back, as that whole shorthand; and if something else follows it
  // (background-image: ...) only from the text of the attribute.
  function own(el, prop) {
    if (!el.hasAttribute("style")) return "";
    var s = inline(el);
    var v = s.getPropertyValue(prop), names = v ? [] : ["background", "border-color", prop.replace(/-color$/, ""), "border"];
    names = names.filter(function (n) { return n.slice(0, 6) === prop.slice(0, 6); });
    for (var i = 0; i < names.length; i++) {
      var whole = s.getPropertyValue(names[i]);
      if (/var\(/.test(whole)) { v = "@" + names[i] + ":" + whole; prop = names[i]; break; }
    }
    if (!v && names.length && [].indexOf.call(s, prop) >= 0) {
      el.getAttribute("style").split(";").forEach(function (d) {
        var m = /^\s*([\w-]+)\s*:([^]*var\([^]*?)(!\s*important)?\s*$/.exec(d);
        if (m && names.indexOf(m[1]) >= 0) v = "@" + m[1] + ":" + m[2].trim() + (m[3] ? "!important" : "");
      });
      // (put back once, it isn't in the text any more)
      var last = (record(el).prev || {})[prop];
      return v || (last && last.own.charAt(0) === "@" ? last.own : "");
    }
    return v && v + (s.getPropertyPriority(prop) ? "!important" : "");
  }
  // What was changed: element -> { on, prev, was, bare, at, pseudo }. `on` has a value() for
  // each property that is changed now, `prev` those from before the last check, and `was` a few
  // older ones: a page that highlights something puts back the color it found there, which can
  // be ours. `bare`: it had no style attribute. `at`: the `epoch` it was done in (see isOutdated()).
  var marks = new WeakMap(), epoch = 1, touched = false;
  function on(el, prop) { var r = marks.get(el); return !!(r && r.on[prop]); }
  function record(el) { var r = marks.get(el); if (!r) marks.set(el, r = { on: {}, prev: null, was: null, bare: false, at: 0, pseudo: null }); return r; }
  // The page's own value of a property, what we set, and how the browser writes that. (Shared
  // by all elements that have the same: a big page has thousands.)
  var values = new Map();
  function value(prop, own, set, ours) {
    var key = prop + "\n" + own + "\n" + set, v = values.get(key);
    if (values.size > 1000) values.clear();
    if (!v) values.set(key, v = { own: own, set: set, ours: ours });
    return v;
  }
  function remember(r, prop, v) {
    var list = ((r.was || (r.was = {}))[prop] || []).filter(function (w) { return w !== v; });
    r.was[prop] = [v].concat(list).slice(0, 5);
  }
  // The values, other than plain colors, that a copy of an element may bring along.
  var written = new Set();
  function isPlainColor(prop, own) { return !own || /-color$/.test(prop) && own.charAt(0) !== "@"; }
  function mark(el, set) {
    var r = record(el), s = inline(el), prev = r.prev || {};
    var props = Object.keys(set).filter(function (p) { return !r.on[p]; });
    if (!props.length) return;
    var olds = props.map(function (p) { return own(el, p); });
    if (!el.hasAttribute("style")) r.bare = true;
    props.forEach(function (p, i) {
      if (!isPlainColor(p, olds[i])) {
        if (written.size > 1000) written.clear();
        written.add(olds[i]);
      }
      el.setAttribute(PROPS[p], olds[i]);
      if (p === "background-color") markField(el);
      s.setProperty(p, set[p], "important");
      var v = prev[p];
      if (!v || v.own !== olds[i] || v.set !== set[p]) {
        if (v) remember(r, p, v);
        v = value(p, olds[i], set[p], s.getPropertyValue(p));
      }
      r.on[p] = v;
    });
    watched(el, r);
  }
  function markField(el) { if (/^(INPUT|TEXTAREA)$/.test(el.tagName)) el.setAttribute(FIELD, ""); } // for fieldRule()
  function watched(el, r) { r.at = epoch; touched = true; el.setAttribute(WATCH, ""); }
  // Takes our colors off one element again, leaving the page's own.
  function unmark(el) { careful(el, takeOff); }
  function takeOff(el) {
    var r = marks.get(el), s = inline(el), whole = [], had = {};
    if (r && Object.keys(r.on).length) {
      for (var p in r.prev) if (!r.on[p]) remember(r, p, r.prev[p]);
      had = r.prev = r.on;
      r.on = {};
    }
    // (one we know: only what was changed in it at some time)
    for (var prop in r ? Object.assign({}, r.was, r.prev) : PROPS) {
      var o = el.getAttribute(PROPS[prop]), last = r && r.prev && r.prev[prop], older = r && r.was && r.was[prop];
      if (o !== null) el.removeAttribute(PROPS[prop]);
      if (!s || !last && !older && o === null) continue;
      var now = s.getPropertyValue(prop), strong = s.getPropertyPriority(prop);
      if (last || older) {
        o = null;
        if (had[prop] && now === had[prop].ours) o = had[prop].own; // (else the page has set it since)
        else if (now && !strong) [last].concat(older || []).some(function (w) { if (w && w.ours === now) o = w.own; return o !== null; });
        if (o === null) continue;
      } else if (!strong || !isPlainColor(prop, o) && !written.has(o)) continue; // a copy
      if (!o) { s.removeProperty(prop); continue; }
      var v = /^(?:@([\w-]+):)?([^]*?)(!important)?$/.exec(o);
      if (v[1]) { s.removeProperty(prop); whole.push(v); }
      else s.setProperty(prop, v[2], v[3] ? "important" : "");
    }
    whole.forEach(function (v) {
      // (the shorthand would undo what follows it)
      var after = [].filter.call(s, function (p) { return p.indexOf(v[1] + "-") === 0 && s.getPropertyValue(p); }).map(function (p) { return [p, s.getPropertyValue(p), s.getPropertyPriority(p)]; });
      s.setProperty(v[1], v[2], v[3] ? "important" : "");
      after.forEach(function (a) { s.setProperty(a[0], a[1], a[2]); });
    });
    if (r) {
      if (r.bare && !el.getAttribute("style")) el.removeAttribute("style");
      r.bare = false;
      r.pseudo = null;
    }
    el.removeAttribute(ATTR_P);
    el.removeAttribute(FIELD);
    if (isEdited(el)) el.removeAttribute(WATCH);
  }
  // One that was dimmed and then away from the page while its colors may have changed, or a copy
  // of a dimmed one.
  function isOutdated(el) {
    if (!el.hasAttribute(WATCH)) return false;
    var r = marks.get(el), id = el.getAttribute(ATTR_P);
    return r ? r.at !== epoch && r.at > 0 || id !== null && !pseudoUsed[id] : !el.shadowRoot || id !== null || el.hasAttribute(ATTR);
  }
  // A color that is still fading (the site's own transition) is read as the color it is
  // fading to. Taking our color off starts such a fade too, from our color to the
  // page's: read mid-fade, our own color would be dimmed a second time.
  var still = false, moving = false; // see atOnce()
  function settled(el, cs, prop, pseudo) {
    var key = CAMEL[prop] || camel(prop), c = cs[key];
    if ((still ? !moving : cs.transitionDuration === "0s") || !el.getAnimations) return c;
    el.getAnimations(pseudo ? { subtree: true } : undefined).forEach(function (a) {
      if (a.transitionProperty !== prop || !a.effect || !a.effect.getKeyframes || pseudo && (a.effect.target !== el || a.effect.pseudoElement !== pseudo)) return;
      var k = a.effect.getKeyframes();
      if (k.length && k[k.length - 1][key]) c = k[k.length - 1][key];
    });
    return c;
  }
  // Gradients (e.g. white "fade" overlays): dim each color stop. Pictures next to them stay.
  function dimGradient(g) {
    return g.replace(/url\((?:"(?:[^"\\]|\\.)*"|[^)]*)\)|\b(?:rgba?|color|oklch|oklab|lch|lab)\([^()]*\)/g, function (m) { var c = parse(m); return c ? dimmed(c) : m; });
  }
  function isGradient(bi) { return bi && bi.indexOf("gradient(") >= 0; }
  // A light area made with a shadow: a wide one without blur (a band across the page, or the
  // inside of a field).
  function dimShadow(v) {
    return v.replace(/(\w+\([^()]*\))( \S+ \S+ 0px (\d+)[\d.]*px)/g, function (m, c, size, wide) { return (wide >= 20 && dimLight(c) || c) + size; });
  }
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
    if (el.nodeType !== 1) return;
    var tag = el.tagName.toUpperCase(), job = { el: el, set: {} }, c, v;
    if (SKIP[tag]) {
      if (media && MEDIA[tag]) planMedia(el, job, jobs);
      return;
    }
    if (!inline(el)) { // (plain XML, shown with a stylesheet)
      if (!el.hasAttribute(ATTR_P) && (c = dimLight(getComputedStyle(el).backgroundColor))) jobs.push({ el: el, set: {}, pseudo: [["", "background-color:" + c + "!important;"]] });
      return;
    }
    if (el.namespaceURI === SVG_NS) {
      // (what is inside an <svg> is looked at from its outermost <svg>)
      if (el.ownerSVGElement || el.tagName !== "svg") return;
      planSvg(el, jobs);
    }
    var cs = getComputedStyle(el), bi = cs.backgroundImage;
    if (CONTROLS[tag] && !on(el, "background-color") && (v = plainLight(el, tag, cs))) {
      if (v === "dark" || el.hasAttribute(ATTR_P) || isEdited(el)) return;
      job.pseudo = [["", "background-color:" + dimmed(parse(v)) + "!important;border-color:" + dimmed({ r: 190, g: 190, b: 190, a: 1 }) + "!important;border-style:solid!important;border-radius:4px!important;" + (shell && tag === "SELECT" && !el.multiple && !(el.size > 1) ? drawnMenu(el, cs) : "")]];
      jobs.push(job);
      return;
    }
    if (!on(el, "background-color") && (c = dimLight(v = settled(el, cs, "background-color"))) && !inherited(el, v)) job.set["background-color"] = c;
    if (!on(el, "background-image") && isGradient(bi)) {
      var g = dimGradient(bi);
      if (g !== bi) job.set["background-image"] = g;
    }
    // (text that is filled with a color or gradient is text)
    if ((job.set["background-color"] || job.set["background-image"]) && /text/.test(cs.webkitBackgroundClip || cs.backgroundClip)) job.set = {};
    if (cs.boxShadow && cs.boxShadow !== "none" && !on(el, "box-shadow") && (c = dimShadow(v = settled(el, cs, "box-shadow"))) !== v) job.set["box-shadow"] = c;
    if (cs.borderWidth && cs.borderWidth !== "0px" && el.namespaceURI !== SVG_NS) planBorders(el, cs, job.set);
    if (!el.hasAttribute(ATTR_P)) {
      var ps = pseudoRules(el);
      if (ps.length) job.pseudo = ps;
    }
    if (!job.pseudo && !Object.keys(job.set).length || isEdited(el)) return;
    job.fades = cs.transitionDuration !== "0s";
    jobs.push(job);
  }
  // A field or button that the site left as the system draws it. Given a background it turns
  // into the box with thick edges of the first browsers, so it gets a softer line around it as
  // well. (No filter: that would lift it above what the site has put over it.) To know one, it
  // is compared with a new one that the page's own styles don't reach.
  var CONTROLS = { INPUT: 1, SELECT: 1, TEXTAREA: 1, BUTTON: 1, PROGRESS: 1, METER: 1 }, plain = {};
  // (its background if that is light, "dark" if it stays as it is, or nothing if it isn't one.
  // What is small, or has a color of its own, stays: a checkbox, a slider, a color field.)
  function plainLight(el, tag, cs) {
    var type = el.type || "", drawn = cs.appearance || cs.webkitAppearance;
    if (type !== "file" && (!drawn || drawn === "none") || type === "image" || type === "hidden") return "";
    if (tag === "PROGRESS" || tag === "METER" || /^(checkbox|radio|range|file)$/.test(type)) return "dark";
    var key = [tag, type, el.disabled, el.multiple || el.size > 1, cs.colorScheme].join();
    var p = plain[key] || (plain[key] = plainLook(tag, type, el, cs.colorScheme));
    return edges(el, cs) !== p.edges ? "" : type !== "color" && dimLight(p.color) ? p.color : "dark";
  }
  // WebKitGTK draws a <select> in white, whatever its background is. So it is drawn here: with an
  // arrow, and as much space around the text (5px, and 16px for the arrow) that it keeps its size.
  // One that the site made too low for that gets only the space there is above and below: with more
  // the text would be cut off.
  function drawnMenu(el, cs) {
    var pad = function (s) { return parseFloat(settled(el, cs, "padding-" + s)) || 0; };
    var rtl = cs.direction === "rtl", room = (el.clientHeight - pad("top") - pad("bottom") - lineHeight(cs.font)) / 2;
    var high = room > 4.5 ? 5 : Math.max(0, room), more = { top: high, right: rtl ? 5 : 21, bottom: high, left: rtl ? 21 : 5 };
    return "appearance:none!important;line-height:normal!important;background-image:conic-gradient(from -45deg at 50% 100%,currentcolor 90deg,transparent 0)!important;background-size:10px 5px!important;background-repeat:no-repeat!important;background-position:" + (rtl ? "left" : "right") + " 8px center!important;"
      + Object.keys(more).map(function (s) { return "padding-" + s + ":" + (pad(s) + more[s]) + "px!important;"; }).join("");
  }
  var ruler = null;
  function lineHeight(font) {
    if (!ruler) ruler = document.createElement("canvas").getContext("2d");
    ruler.font = font;
    var m = ruler.measureText("x");
    return m.fontBoundingBoxAscent + m.fontBoundingBoxDescent;
  }
  // (Not the style of the line, which a button changes while it is pressed.)
  function edges(el, cs) { return [settled(el, cs, "background-color"), cs.backgroundImage, cs.borderTopWidth, settled(el, cs, "border-top-color")].join(); }
  function plainLook(tag, type, el, scheme) {
    var host = document.createElement("div"), one = document.createElement(tag);
    host.id = "wl-probe";
    host.style.cssText = "all:initial!important;position:absolute!important;visibility:hidden!important;color-scheme:" + scheme + "!important";
    if (tag === "INPUT") one.type = type;
    if (tag === "SELECT") { one.multiple = el.multiple; one.size = el.size; }
    one.disabled = el.disabled;
    var root = host.attachShadow({ mode: "closed" });
    root.appendChild(one);
    document.documentElement.appendChild(host);
    var cs = getComputedStyle(one), look = { color: cs.backgroundColor, edges: edges(one, cs) };
    host.remove();
    return look;
  }
  // Something in an editor, which is not the editor itself. (Also a part of it that can't be edited.)
  var editors = null; // (are there any? looked up once each time something is checked)
  function isEdited(el) {
    if (editors === null) editors = document.designMode === "on" || Array.from(roots).some(function (r) { return !!r.querySelector("[contenteditable]"); });
    if (!editors) return false;
    var p = up(el);
    if (!p || el === document.body) return false;
    return !!(el.isContentEditable && p.isContentEditable || p.closest && p.closest('[contenteditable]:not([contenteditable="false" i])'));
  }
  // background: inherit, from a parent that is dimmed already.
  function inherited(el, color) { var p = el.parentElement; return !!p && on(p, "background-color") && getComputedStyle(p).backgroundColor === color; }
  // A picture for which the site has a filter of its own (one that is inverted in its dark
  // look, say) keeps that, and is dimmed as well. The others have the rule in mediaRule().
  function planMedia(el, job, jobs) {
    var f = settled(el, getComputedStyle(el), "filter"), ours = "brightness(" + bright() + ")";
    if (!f || f === ours || on(el, "filter") || isEdited(el)) return;
    job.set.filter = f === "none" ? ours : f + " " + ours;
    jobs.push(job);
  }
  // Light lines between light parts. (A white outline on something dark is left alone, as text is.)
  function planBorders(el, cs, set) {
    var light = null;
    BORDERS.forEach(function (prop, i) {
      if (cs[WIDTHS[i]] === "0px" || on(el, prop)) return;
      var c = dimLight(settled(el, cs, prop));
      if (c && (light === null ? light = onLight(el) : light)) set[prop] = c;
    });
  }
  // Is what is behind this element light? (the nearest background at or above it)
  function onLight(el) {
    for (; el; el = up(el)) {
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
    var shapes = find(svg, "rect,path,polygon,circle,ellipse");
    for (var i = 0; i < shapes.length && i < 400; i++) {
      var b = shapes[i].getBoundingClientRect();
      if (b.width * b.height * 4 >= area && !shapes[i].closest("defs,mask,clipPath,symbol,marker,pattern")) planPaint(shapes[i], ["fill", "stroke"], jobs);
    }
  }
  function byId(el, id) { var r = el.getRootNode(); return r.getElementById ? r.getElementById(id) : null; }
  function planPaint(el, props, jobs) {
    var cs = getComputedStyle(el), job = { el: el, set: {} };
    if (cs.opacity < 0.5) return;
    props.forEach(function (prop) {
      if (on(el, prop) || cs[prop + "Opacity"] < 0.5) return;
      var v = settled(el, cs, prop), ref = /^url\("?#([^")]+)"?\)/.exec(v), c = dimLight(v);
      if (c) job.set[prop] = c;
      else if (ref) planPaintServer(byId(el, ref[1]), jobs, 0);
    });
    if (Object.keys(job.set).length) jobs.push(job);
  }
  // A <linearGradient> or <radialGradient> (which can take its colors from another one), or a <pattern>.
  function planPaintServer(def, jobs, depth) {
    if (!def || depth > 3) return;
    if (def.tagName === "pattern") {
      find(def, "rect,path,polygon,circle,ellipse").slice(0, 50).forEach(function (el) { planPaint(el, ["fill", "stroke"], jobs); });
      return;
    }
    var stops = find(def, "stop"), from = def.getAttribute("href") || def.getAttribute("xlink:href") || "";
    stops.forEach(function (el) {
      var c = !on(el, "stop-color") && dimLight(settled(el, getComputedStyle(el), "stop-color"));
      if (c) jobs.push({ el: el, set: { "stop-color": c } });
    });
    if (!stops.length && from.charAt(0) === "#") planPaintServer(byId(def, from.slice(1)), jobs, depth + 1);
  }
  function apply(jobs) { jobs.forEach(function (j) { careful(j.el, function () { applyOne(j); }); }); }
  function applyOne(j) {
    var el = j.el;
    if (inline(el)) mark(el, j.set);
    if (!j.pseudo || el.hasAttribute(ATTR_P)) return;
    // One rule per look, shared by every element with that look, so checking an
    // element again never adds a rule.
    var key = looksKey(j.pseudo), id = pseudoIds[key], r = record(el);
    if (!id) {
      if (looks.length >= looksMax) tidyLooks();
      id = pseudoIds[key] = String(++pid);
      pseudoUsed[id] = key;
      if (!sheets.looks) css("looks", " ");
      j.pseudo.forEach(function (r) {
        try { sheets.looks.insertRule("[" + ATTR_P + '="' + id + '"]' + r[0] + "{" + r[1] + "}", looks.length); looks.push(id); } catch (e) {}
      });
    }
    r.pseudo = j.pseudo;
    el.setAttribute(ATTR_P, id);
    markField(el);
    watched(el, r);
  }
  // The rules in the "looks" sheet, by id. A color that keeps changing leaves one behind each
  // time: those that nothing has any more are taken out now and then.
  var looks = [], looksMax = 200, pseudoUsed = {};
  function looksKey(pseudo) { return pseudo.map(function (r) { return r[0] + "{" + r[1] + "}"; }).join(""); }
  function tidyLooks() {
    var used = {};
    all("[" + ATTR_P + "]").forEach(function (el) { used[el.getAttribute(ATTR_P)] = 1; });
    for (var i = looks.length - 1; i >= 0; i--) {
      if (used[looks[i]]) continue;
      sheets.looks.deleteRule(i);
      delete pseudoIds[pseudoUsed[looks[i]]];
      delete pseudoUsed[looks[i]];
      looks.splice(i, 1);
    }
    looksMax = Math.max(200, looks.length * 2);
  }
  // Optional: images, video and canvas get a plain brightness filter at the same strength.
  // (Not stronger than a filter of the site's own: see planMedia.)
  function bright() { return String(Math.round(100 - level) / 100); }
  // The pages of a PDF are drawings (canvas) in the web engine's viewer, but they are what a
  // white page is elsewhere.
  var isPdf = location.protocol === "webkit-pdfjs-viewer:";
  function mediaRule() {
    var which = media ? "img, video, canvas" : isPdf ? "canvas" : "";
    css("media", level > 0 && which ? ":where(" + which + ") { filter: brightness(" + bright() + "); }" : "");
  }
  // Is the page drawn on something dark (color-scheme: dark, in its style or in a <meta>)?
  function darkCanvas() {
    var h = document.documentElement, probe = document.createElementNS(HTML_NS, "div");
    if (!probe.style) return false;
    probe.id = "wl-probe";
    probe.style.cssText = "all:initial!important;color-scheme:inherit!important;display:none!important;background-color:Canvas!important";
    h.appendChild(probe);
    var c = parse(getComputedStyle(probe).backgroundColor);
    probe.remove();
    return !!c && lum(c) < 0.4;
  }
  // A page made dark by inverting all of it: dimming would make it lighter.
  function isInverted() {
    return [document.documentElement, document.body].some(function (e) {
      var m = e && /invert\(([\d.]+)/.exec(getComputedStyle(e).filter);
      return !!m && m[1] > 0.5;
    });
  }
  // Is the page that a frame is in drawn on something dark? Then a frame that isn't has a white
  // canvas of its own. (Known for a frame of the same site, or if the page around it said so.)
  var toldDark = false;
  function onDarkPage() {
    try {
      var f = window.frameElement, dark = above.__wlDim.dark();
      return dark && !(f && /^(only )?light( only)?$/.test(above.getComputedStyle(f).colorScheme));
    } catch (e) { return toldDark; }
  }
  // The page canvas is white when neither <html> nor <body> paints a background.
  function canvas() {
    var h = document.documentElement, b = document.body;
    if (!h || on(h, "background-color") || h.hasAttribute(ATTR_P) || (b && on(b, "background-color"))) return;
    var hs = getComputedStyle(h), bs = b && getComputedStyle(b);
    if (painted(hs.backgroundColor) || (bs && painted(bs.backgroundColor)) || isInverted() || darkCanvas() || (framed && !onDarkPage())) return;
    var c = dimmed({ r: 255, g: 255, b: 255, a: 1 });
    // A picture or gradient on <body> fills the window only while <html> has nothing.
    var where = bs && bs.backgroundImage !== "none" && hs.backgroundImage === "none" ? b : h;
    if (inline(where)) mark(where, { "background-color": c }); else apply([{ el: where, set: {}, pseudo: [["", "background-color:" + c + "!important;"]] }]);
  }
  // What a field says while it is empty (also a date) is light grey, and is made as much darker as
  // the field is, or it could not be read. (A filter: what is black there stays black.) With an
  // attribute that nothing but a field gets: each time an element gets or loses one that is in
  // such a rule, Chromium works out the styles of all that is in it again.
  function fieldRule() {
    css("fields", ["::placeholder", "::-webkit-datetime-edit", "::-webkit-inner-spin-button"].map(function (p) {
      return "[" + FIELD + "]" + p + " { filter: brightness(" + bright() + "); }";
    }).join(" "));
  }
  // The page's scrollbar, if it is the browser's plain one. A site that styled its own
  // (::-webkit-scrollbar, or scrollbar-color) keeps it: a scrollbar-color set here would
  // undo that. <body> sets it back to auto, so scrolling parts inside the page keep theirs.
  var bar = false;
  function scrollbar() {
    var h = document.documentElement;
    if (bar || framed || !h || !document.body || !document.body.attachShadow) return;
    var cs = getComputedStyle(h), width = window.innerWidth - h.clientWidth;
    if (width <= 0 || cs.scrollbarColor !== "auto" || darkCanvas()) return;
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
    bar = true;
    css("bar", ":where(html) { scrollbar-color: rgb(125, 125, 125) " + dimmed({ r: 250, g: 250, b: 250, a: 1 }) + "; } :where(body) { scrollbar-color: auto; }");
  }
  function scan() {
    var jobs = [];
    if (!isInverted()) each(document, function (el) { careful(el, function () { plan(el, jobs); }); });
    surface = pageColor(jobs);
    apply(jobs);
  }
  function isInnerSvg(el) { return el.namespaceURI === SVG_NS && !!el.ownerSVGElement; }
  function outerSvg(el) { while (el.ownerSVGElement) el = el.ownerSVGElement; return el; }
  // The backgrounds <html> and <body> will show once `jobs` are applied.
  function pageColor(jobs) {
    return isInverted() + [document.documentElement, document.body].map(function (e) {
      if (!e) return "";
      var css = settled(e, getComputedStyle(e), "background-color");
      jobs.forEach(function (j) { if (j.el === e && j.set["background-color"]) css = j.set["background-color"]; });
      var c = parse(css);
      return c ? [c.r, c.g, c.b, c.a].join() : css;
    }).join(";");
  }
  // The same, as light, dark or nothing.
  function tone(colors) { return colors.replace(/([\d.]+),([\d.]+),([\d.]+),([\d.]+)/g, function (m, r, g, b, a) { return a < 0.5 ? "none" : lum({ r: r, g: g, b: b }) >= 0.4 ? "light" : "dark"; }); }
  function count(el) { return el.getElementsByTagName ? el.getElementsByTagName("*").length : 0; }
  // Whatever was dimmed in `el` (or is it), in shadow roots too, is to be checked again.
  function gather(el) {
    function add(d) { stale.add(d); if (d.shadowRoot) gather(d.shadowRoot); }
    if (el.nodeType === 1 && el.hasAttribute(WATCH)) add(el);
    if (el.querySelectorAll) find(el, WATCHED).forEach(add);
  }
  // For one that changes all the time: a part of it, spread over the page. If nothing got
  // another color there, nothing did; else the whole page is checked.
  function sample(el, samples) {
    var before = stale;
    stale = new Set();
    gather(el);
    var found = Array.from(stale), step = Math.ceil(found.length / BATCH);
    stale = before;
    found.forEach(function (d, i) {
      if (i % step) return;
      stale.add(d);
      // (one with an animation of the site's has another color each time)
      if (step > 1 && !(d.getAnimations && d.getAnimations().some(function (a) { return a.animationName; }))) samples.set(d, styleOf(d));
    });
  }
  function styleOf(el) { return (el.getAttribute("style") || "").split(/; ?/).sort().join(";"); }
  // While the page is still coming, its stylesheets may be on their way: nothing is shown
  // yet, and what a color will be isn't known.
  function waitsForStyle() {
    return document.readyState === "loading" && find(document, 'head link[rel~="stylesheet"]').some(function (l) {
      return !l.sheet && !l.disabled && !failed.has(l) && !!l.href && (!l.media || matchMedia(l.media).matches);
    });
  }
  var failed = new WeakSet();
  // Set when the page is there (1) and when all that belongs to it is (2), for flush().
  var loaded = 0;
  function soon() { if (!frame) frame = requestAnimationFrame(flush); }
  // New content and changed elements are handled once per frame, before it is drawn.
  // A change can recolor what is inside the element too (YouTube's seek bar is yellow
  // while its player has the class for an ad, and red again after), so whatever was
  // dimmed in there is checked again: our color comes off, the page's own is read, and
  // it is dimmed again or left alone. A few hundred a frame, so a big page stays smooth.
  function flush() {
    frame = 0;
    if (here !== document) return moveIn();
    if (missed) return check();
    if (document.readyState === "loading" && !document.body) return;
    if (waitsForStyle()) return soon();
    listen();
    adopt(document); // (a site that sets its own adopted stylesheets throws ours out)
    var jobs = [], batch = [], drawings = new Set(), seen = new Set(), samples = new Map(), inverted = isInverted();
    var html = document.documentElement, body = document.body, themed = changed.has(html) || changed.has(body);
    var root = themed || alone.has(html) || alone.has(body);
    if (themed) epoch++;
    seenChanges(function () {
      if (frame) { cancelAnimationFrame(frame); frame = 0; } // (asked for by the last changes, which are in this one)
      alone.forEach(function (el) {
        if (batch.length >= BATCH) return;
        alone.delete(el);
        if (el.isConnected) batch.push(el);
      });
      var self = batch.length;
      changed.forEach(function (some, el) { if (el.isConnected) (some ? sample : gather)(el, samples); });
      if (loaded === 2) sample(document, samples);
      stale.forEach(function (el) {
        if (batch.length >= BATCH + self) return;
        stale.delete(el);
        if (el.isConnected) batch.push(el);
      });
      batch.forEach(unmark);
      // (while a page comes in, an element and all that is in it are each in `added`)
      var walked = new Set();
      added.forEach(function (n) { if (n.isConnected && !walked.has(n)) each(n, function (el) { walked.add(el); careful(el, function () { if (isOutdated(el)) takeOff(el); }); }); });
      // (a <body> can come later than the first look, or be replaced)
      if (surface === null || batch.indexOf(html) >= 0 || batch.indexOf(body) >= 0 || added.has(body)) canvas();
      // (a shape is checked by checking the whole drawing it is in, once)
      var look = function (el) {
        if (seen.has(el) || inverted) return;
        seen.add(el);
        careful(el, function () { if (isInnerSvg(el)) drawings.add(outerSvg(el)); else plan(el, jobs); });
      };
      batch.forEach(look);
      // What wasn't light before can be now, in what is inside too: all of it in a small
      // part of the page, else what is directly in it.
      changed.forEach(function (some, el) {
        if (!el.isConnected || isOdd(el)) return;
        look(el);
        if (isInnerSvg(el) || el.namespaceURI === SVG_NS) return;
        if (count(el) <= SMALL) each(el, look); else [].slice.call(el.children, 0, SMALL).forEach(look);
      });
      walked.forEach(look);
      // All is there: a last look at what isn't dimmed, and a sample of what is.
      if (loaded === 2) each(document, function (el) { if (!el.hasAttribute(WATCH) && !isInnerSvg(el)) look(el); });
      drawings.forEach(function (svg) { planSvg(svg, jobs); });
      changed.clear();
      added.clear();
      // The page's own background changed with a class or attribute on <html> or <body>: a
      // site switching between its dark and light looks, which recolors parts that weren't
      // light before too. So look at the whole page again. (A color written there directly
      // is only that color, unless it makes a light page dark.)
      if (surface === null) surface = pageColor(jobs);
      else if (root) {
        var now = pageColor(jobs);
        if (themed ? now !== surface : tone(now) !== tone(surface)) recheckSoon(); else surface = now;
      }
      apply(jobs);
      if (loaded) scrollbar();
      loaded = 0;
      if ([].some.call(Array.from(samples), function (s) { return !stale.has(s[0]) && styleOf(s[0]) !== s[1]; })) recheckSoon();
      // New content on a site that fades its backgrounds would fade from white.
      jobs.forEach(function (j) {
        if (j.fades && walked.has(j.el)) j.el.getAnimations().forEach(function (a) { if (PROPS[a.transitionProperty]) a.finish(); });
      });
    });
    if (stale.size || alone.size) soon();
  }
  // Styles that arrive after the page was scanned repaint elements that were already
  // checked, with no change to the elements themselves. GitHub, for one, loads a
  // stylesheet for each part of the page as it is needed, which left white patches.
  // So the whole page is checked again when a stylesheet loads or a <style> is added
  // or rewritten, what is already dimmed included. On big pages a check takes a
  // while, so they are spaced out, and more so if there is always a reason for another.
  var recheckQueued = false, lastCheck = 0, lastCheckMs = 0, busy = 0;
  function recheckSoon() {
    if (recheckQueued || !obs || (document.readyState === "loading" && !document.body)) return;
    recheckQueued = true;
    busy = Date.now() - lastCheck < 2000 ? busy + 1 : 0;
    setTimeout(function () {
      requestAnimationFrame(function again() {
        if (obs && waitsForStyle()) return requestAnimationFrame(again);
        recheckQueued = false;
        if (obs) check();
      });
    }, Math.max(0, lastCheck + Math.max(250, lastCheckMs * 4) * (busy > 4 ? 4 : 1) - Date.now()));
  }
  function check() {
    var t0 = Date.now();
    missed = false;
    epoch++; // (for what is away from the page now)
    listen();
    seenChanges(function () {
      prune();
      roots.forEach(adopt);
      atOnce(function () {
        all(WATCHED).forEach(unmark);
        [stale, added, changed, alone].forEach(function (s) { s.clear(); });
        canvas();
        scan();
        scrollbar();
      });
    });
    lastCheck = Date.now();
    lastCheckMs = lastCheck - t0;
    if (askers.size && isDark() !== toldFrames) tell();
  }
  // WolfLite's own <style> elements (ids starting wl-) don't count.
  function isPageStyle(n) { return n.nodeType === 1 && n.tagName === "STYLE" && String(n.id || "").indexOf("wl-") !== 0; }
  function isSheetLink(n) { return n.nodeType === 1 && n.tagName === "LINK" && /stylesheet/i.test(n.rel || ""); }
  function onLoad(e) { if (e.target && isSheetLink(e.target)) recheckSoon(); }
  function onError(e) { if (e.target && e.target.tagName === "LINK") failed.add(e.target); }

  function isPage(el) { return el === document.documentElement || el === document.body; }
  // The dark look of a page can also be just this in its style.
  function lookIn(style) { return style ? (/(^|;)\s*color-scheme\s*:[^;]*/i.exec(style) || [""])[0] + (/filter\s*:[^;]*invert\([^;]*/i.exec(style) || [""])[0] : ""; }
  // The colors in a style attribute. Sites that animate do so by writing other things there
  // (or a variable with a size or a number) all the time.
  function colorsIn(style) {
    if (!style || !/--|back|bord|fill|stro|stop|shad/.test(style)) return "";
    return style.split(";").filter(function (d) {
      return /^\s*(background(?!-pos|-size)|border(?!-rad|-sp)|fill|stroke(?!-)|stop-color|box-shadow)|^\s*--[^:]+:\s*(#|rgb|hsl|hwb|ok|lab|lch|color|light-|var|\w+-gradient|[a-z]+\s*$|[\d.]+%?([ ,]+[\d.]+%?){2}\s*$)/i.test(d);
    }).join(";");
  }
  function varsIn(colors, others) { return colors.split(";").filter(function (d) { return /^\s*--/.test(d) !== !!others; }).join(";"); }
  // One that keeps changing is followed less often until it has been quiet for a while: with a
  // lot in it (a scroll position written on <html>) up to every 2 s, else 4 times a second. Each
  // attribute counts for itself: next to that scroll position, a class for the dark look is
  // followed at once.
  var often = new WeakMap();
  function noteChange(el, name) {
    if (changed.get(el) === false || isOdd(el)) return; // (it is about to be looked at)
    var names = often.get(el), now = Date.now();
    if (!names) often.set(el, names = {});
    var o = names[name];
    if (!o || now - o.last > 1000) o = names[name] = { n: 0, at: 0, big: count(el) > SMALL };
    o.last = now;
    if (o.waits) return;
    var next = o.at + (o.big ? (o.n < 3 ? 0 : Math.min(2000, 100 << Math.min(o.n - 3, 5))) : o.n < 10 ? 0 : 250);
    if (o.n > 2 && stale.size) next = Math.max(next, now + 500); // (still busy with the last one)
    if (now >= next) { o.n++; o.at = now; changed.set(el, o.big && o.n > 3); soon(); return; }
    o.waits = true;
    setTimeout(function () { o.waits = false; if (obs && el.isConnected) noteChange(el, name); }, next - now);
  }
  // A color written into the style of an element changes only that element. If that goes on
  // (an animation, or a page that keeps putting back its own), it is left as the page has it
  // until it is quiet, each time for longer. The page itself is always followed.
  var paces = new WeakMap();
  function follow(el) {
    if (!isPage(el)) {
      var o = paces.get(el), now = Date.now();
      if (!o || now - o.last > 3000 + o.wait) paces.set(el, o = { n: 0, wait: 0 });
      o.last = now;
      if (++o.n > 40) { o.wait = Math.min(10000, (o.wait || 200) * 2); return pause(el, { wait: o.wait, since: now }); }
    }
    alone.add(el);
    soon();
  }
  // Those whose style isn't looked at each time it changes, but every half a second.
  var paused = new Map(), sweeping = 0, dull = new WeakMap();
  function pause(el, p) { paused.set(el, p); if (!sweeping) sweeping = setTimeout(sweep, 500); }
  function sweep() {
    sweeping = 0;
    var now = Date.now();
    if (!obs) paused.clear();
    paused.forEach(function (p, el) {
      if (!el.isConnected) return paused.delete(el);
      var moved = p.moved;
      p.moved = false;
      if (p.wait) {
        if (moved) p.since = now;
        else if (now - p.since >= p.wait) { paused.delete(el); alone.add(el); soon(); }
        return;
      }
      var colors = colorsIn(el.getAttribute("style"));
      if (colors !== p.colors) { paused.delete(el); recolored(el, colors, p.colors); }
      else if (!moved) paused.delete(el);
    });
    if (paused.size) sweeping = setTimeout(sweep, 500);
  }
  function noteStyle(el, before) {
    if (isOdd(el)) return;
    if (isPage(el) && lookIn(el.getAttribute("style")) !== lookIn(before)) recheckSoon();
    var now = colorsIn(el.getAttribute("style")), was = colorsIn(before);
    if (now !== was) { dull.delete(el); return recolored(el, now, was); }
    // (moved ten times and still the same colors: likely an animation)
    var n = (dull.get(el) || 0) + 1;
    dull.set(el, n);
    if (n >= 10 && !isPage(el)) pause(el, { colors: now });
  }
  // (a color in a variable can be used anywhere in the element, and one of <html> anywhere)
  function recolored(el, now, was) {
    var vars = varsIn(now) !== varsIn(was);
    if (vars && isPage(el)) newVars();
    else if (vars || el.namespaceURI === SVG_NS) noteChange(el, "style");
    if (varsIn(now, true) !== varsIn(was, true)) follow(el);
  }
  // A theme kept in variables on <html>: the whole page is checked. If they change all the time,
  // only what the page itself has for a color, and the rest when that is over.
  var varsN = 0, varsAt = 0, varsWait = 0;
  function newVars() {
    var now = Date.now();
    if (now - varsAt > 1500) varsN = 0;
    varsAt = now;
    follow(document.documentElement);
    if (document.body) follow(document.body);
    if (++varsN <= 2) return recheckSoon();
    if (!varsWait) varsWait = setTimeout(function over() {
      varsWait = Date.now() - varsAt < 500 ? setTimeout(over, 500) : 0;
      if (!varsWait) recheckSoon();
    }, 500);
  }
  var WHAT = { childList: true, subtree: true, attributes: true, attributeOldValue: true };
  // (nothing is drawn while the tab is out of sight, and what piles up would keep parts in
  // memory that the page has removed: then the whole page is checked when it is seen again)
  var missed = false;
  function noteAll(muts) {
    var restyled = false, styled = new Set();
    muts.forEach(function (m) {
      var t = m.target;
      if (m.type === "attributes") {
        if (paused.size && m.attributeName === "style" && paused.has(t)) { paused.get(t).moved = true; return; }
        var a = m.attributeName || "";
        if (a.indexOf("data-wl-") === 0) return;
        if (isSheetLink(t) || isPageStyle(t)) { restyled = true; return; }
        // inside a drawing only shapes we dimmed (sites animate thousands of others)
        if (isInnerSvg(t) && !t.hasAttribute(WATCH)) return;
        if (a !== "style") return noteChange(t, a);
        // (the first one has the value from before all of them)
        if (!styled.has(t)) { styled.add(t); noteStyle(t, m.oldValue); }
      } else {
        // (a <style> in a shadow root only counts there)
        var inShadow = function () { var r = t.getRootNode && t.getRootNode(); if (!r || !r.host) return false; added.add(r); return true; };
        if (isPageStyle(t) && !inShadow()) restyled = true;
        m.addedNodes.forEach(function (n) { if (n.nodeType === 1) { added.add(n); if (isPageStyle(n) && !inShadow()) restyled = true; } });
        if (m.removedNodes) m.removedNodes.forEach(function (n) {
          if (isPageStyle(n) || isSheetLink(n)) restyled = true;
          if (roots.size > 1 && !pruning) pruning = setTimeout(prune, 1000);
        });
      }
    });
    if (document.hidden && added.size + changed.size > 500) { missed = true; added.clear(); changed.clear(); }
    if (added.size || missed) soon();
    if (restyled) recheckSoon();
  }
  // What an animation writes comes just before a frame is drawn, and waiting for the next one
  // would show the page's color and ours in turn. So if it is only that, it is done right away
  // (not again and again, if the page answers each time).
  var lastNow = 0;
  function nowAlone() {
    var now = Date.now();
    if (!alone.size || alone.size > BATCH || added.size || changed.size || stale.size || surface === null || document.hidden || now - lastNow < 4) return;
    lastNow = now;
    if (frame) cancelAnimationFrame(frame);
    flush();
  }
  // Runs fn, which changes the page, without taking its changes for the page's own.
  function seenChanges(fn) {
    editors = null;
    if (obs) noteAll(obs.takeRecords());
    fn();
    if (obs) obs.takeRecords();
  }
  // Chromium keeps the window (and this script in it) when a page that was used early takes the
  // place of the blank one in a frame: everything begins again then.
  var here = document;
  function moveIn() {
    if (here === document) return;
    here = window.__wlDim.doc = document;
    sheets = {};
    restore();
    run();
  }
  function watch() {
    if (obs) return;
    obs = new MutationObserver(function (muts) { noteAll(muts); nowAlone(); });
    roots.forEach(function (r) { obs.observe(r, WHAT); });
    clearInterval(looking);
    looking = setInterval(lookAround, 1500);
  }
  // What a page's style does by itself, without a change in the page: the mouse over a row,
  // a field you type in, a button that stays pressed, a wider window, the system's dark look.
  function chain(el) { var c = []; for (; el; el = up(el)) c.push(el); return c; }
  // The mouse. What it went into (the biggest part around it that is small) is tried out, at
  // most every 0.1 s; if it has other colors under the mouse it is `lit`: checked again each time
  // the mouse goes on to something else in it, until it has left.
  var entered = new Set(), lit = new Set(), hoverAt = 0, hovering = false;
  function pointed(e) {
    if (!obs) return;
    if (e.type === "mouseover") {
      var from = e.relatedTarget ? chain(e.relatedTarget) : [];
      var el = chain(e.composedPath()[0]).filter(function (x) { return x.nodeType === 1 && from.indexOf(x) < 0 && !isOdd(x) && count(x) <= SMALL; }).pop();
      if (el) entered.add(el);
    } else if (e.relatedTarget) return; // (mouseout: only when it leaves the page)
    if (hovering || !entered.size && !lit.size) return;
    hovering = true;
    var wait = hoverAt + 100 - Date.now();
    if (wait > 0) setTimeout(function () { requestAnimationFrame(hovered); }, wait); else requestAnimationFrame(hovered);
  }
  function hovered() {
    hovering = false;
    hoverAt = Date.now();
    if (!obs) return;
    lit.forEach(function (el) { changed.set(el, false); if (!el.isConnected || !el.matches(":hover")) lit.delete(el); });
    entered.forEach(function (el) {
      if (!el.isConnected || !el.matches(":hover") || isInnerSvg(el) || Array.from(lit).some(function (l) { return l.contains(el); })) return;
      if (differs(el)) { lit.add(el); changed.set(el, false); }
    });
    entered.clear();
    if (!changed.size) return;
    if (frame) cancelAnimationFrame(frame);
    flush();
  }
  // Has the page other colors in this part than when it was dimmed? Looks under ours, and puts
  // them back. (With the site's fades off, or it would be told of some that began and ended.)
  function differs(part) {
    var inside = [], jobs = [], had = new Map(), same;
    seenChanges(function () {
      each(part, function (el) { inside.push(el); });
      var ours = inside.filter(function (el) { return el.hasAttribute(WATCH) && marks.has(el) && !isInnerSvg(el); });
      ours.forEach(function (el) {
        var r = marks.get(el), set = {};
        for (var p in r.on) set[p] = r.on[p].set;
        if (Object.keys(set).length || r.pseudo) had.set(el, { el: el, set: set, pseudo: r.pseudo });
        el.setAttribute(STILL, "");
      });
      ours.forEach(unmark);
      inside.forEach(function (el) { careful(el, function () { plan(el, jobs); }); });
      var key = function (j) { return JSON.stringify(j.set) + looksKey(j.pseudo || []); };
      jobs = jobs.filter(function (j) { return !isInnerSvg(j.el); });
      same = jobs.length === had.size && jobs.every(function (j) { return had.has(j.el) && key(had.get(j.el)) === key(j); });
      apply(same ? jobs : Array.from(had.values()));
      ours.forEach(function (el) { void getComputedStyle(el).color; });
      ours.forEach(function (el) { el.removeAttribute(STILL); });
    });
    return !same;
  }
  function used(e) {
    var t = obs && e.composedPath()[0];
    if (!t || t.nodeType !== 1) return;
    changed.set((e.type === "change" && up(t)) || t, false);
    soon();
  }
  // The site's animation is over: the color it ends on can stay.
  function animated(e) { if (obs && e.target.nodeType === 1) follow(e.target); }
  var resized = 0;
  function onResize() { clearTimeout(resized); resized = setTimeout(recheckSoon, 150); }
  // (Again and again: document.open() takes them away. One that is there isn't added twice.)
  function listen() {
    var quietly = { capture: true, passive: true };
    document.addEventListener("load", onLoad, true);
    document.addEventListener("error", onError, true);
    ["mouseover", "mouseout"].forEach(function (t) { document.addEventListener(t, pointed, quietly); });
    document.addEventListener("animationend", animated, quietly);
    ["focusin", "focusout", "change"].forEach(function (t) { document.addEventListener(t, used, quietly); });
    window.addEventListener("resize", onResize);
    if (!shell) window.addEventListener("message", told, true);
  }
  if (window.matchMedia) matchMedia("(prefers-color-scheme: dark)").addEventListener("change", recheckSoon);
  // What nothing tells of: a site that set its own adopted stylesheets, which throws ours out,
  // and a document that became an editor (designMode).
  var looking = 0;
  function lookAround() {
    moveIn();
    if (document.hidden || document.readyState === "loading") return;
    adopt(document);
    if (document.designMode === "on") seenChanges(function () { all(WATCHED).forEach(function (el) { if (isEdited(el)) unmark(el); }); });
  }

  // Parts that were away from the page when dimming was turned off still have our colors.
  var leftovers = null;
  function restore() {
    if (obs) { obs.disconnect(); obs = null; clearInterval(looking); }
    if (frame) { cancelAnimationFrame(frame); frame = 0; }
    all(WATCHED).forEach(clean);
    [added, changed, alone, stale, entered, lit, paused].forEach(function (s) { s.clear(); });
    ["looks", "bar", "media", "fields"].forEach(function (n) { css(n, ""); });
    roots = new Set([document]);
    bar = missed = false;
    pseudoIds = {};
    pseudoUsed = {};
    looks = [];
    surface = null;
    epoch++;
  }
  function clean(el) { unmark(el); el.removeAttribute(WATCH); }
  function cleanLater() {
    if (leftovers) leftovers.disconnect();
    leftovers = null;
    if (level > 0 || !touched) return;
    leftovers = new MutationObserver(function (muts) {
      muts.forEach(function (m) { m.addedNodes.forEach(gather); });
      stale.forEach(clean);
      stale.clear();
      leftovers.takeRecords();
    });
    leftovers.observe(document, { childList: true, subtree: true });
  }
  function run() {
    mediaRule();
    listen();
    if (!(level > 0)) return;
    fieldRule();
    if (!sheets.still) css("still", STILL_RULE);
    adopt(document);
    watch();
    if (document.readyState === "loading") { // flush() does it, as the page comes in
      if (document.documentElement) added.add(document.documentElement);
      return soon();
    }
    seenChanges(function () { canvas(); scan(); scrollbar(); });
  }

  // Some sites ease their own background changes (transition: background-color ...),
  // which would make those parts fade in after the rest. Transitions are off for the
  // one moment of the switch, so everything changes together.
  // (No fade begins then, but one that is on its way, of something else, goes on: a site may
  // wait for its end.)
  var STILL_RULE = ["", "::before", "::after"].map(function (p) { return "[" + STILL + "]" + p; }).join() + "{ transition-duration: 0s !important; transition-delay: 0s !important; }";
  function atOnce(fn) {
    moving = false;
    editors = null;
    roots.forEach(function (r) { moving = moving || !r.getAnimations || r.getAnimations().length > 0; });
    still = true;
    css("still", "*, *::before, *::after { transition-duration: 0s !important; transition-delay: 0s !important; }");
    fn();
    if (document.body) void document.body.offsetWidth; // apply the new colors while transitions are off
    css("still", STILL_RULE);
    still = false;
  }
  // Turning on, off, or changing strength: undo and redo in the same task, so no frame
  // is drawn in between.
  function setTo(l, m) {
    level = l | 0;
    if (m !== undefined) media = !!m;
    atOnce(function () { restore(); run(); });
    cleanLater();
    tell();
  }
  window.__wlDim = function (l, m) {
    setTo(l, m);
    window.WL_DIM = level;
    window.WL_DIM_MEDIA = media;
  };
  window.__wlDim.doc = document;
  window.__wlDim.dark = isDark;
  window.__wlDim.stop = function () {
    if (obs) obs.disconnect();
    obs = null;
    clearInterval(looking);
    window.removeEventListener("message", told, true);
  };
  function isDark() { var d = false; seenChanges(function () { d = !!document.documentElement && darkCanvas(); }); return d; }

  // Linux: the shell itself tells each page and frame (dim_linux.rs), and no page hears of it.
  // Windows: the shell only reaches the page, which passes the setting on to the frames that
  // asked for it. Any page can send such a message, so there is little it can do: it never
  // turns dimming on in a frame that came without, and has no more than the setting's range.
  var askers = new Set(), toldFrames = false, came = level;
  function answer(w) { w.postMessage({ wlDim: [level, media, toldFrames] }, "*"); }
  function tell() {
    askers.forEach(function (w) { if (w.closed) askers.delete(w); });
    if (!askers.size) return;
    toldFrames = isDark();
    askers.forEach(answer);
  }
  function isMine(w) { try { return (parentIs ? parentIs.call(w) : w.parent) === window; } catch (e) { return false; } }
  function told(e) {
    moveIn();
    var d = e.data && e.data.wlDim;
    if (!d) return;
    e.stopImmediatePropagation();
    if (d === "?") {
      if (!e.source || !isMine(e.source)) return;
      askers.forEach(function (w) { if (w.closed) askers.delete(w); });
      if (!askers.size) toldFrames = isDark();
      askers.add(e.source);
      answer(e.source);
      return;
    }
    var l = d[0];
    if (!framed || e.source !== above || l !== (l | 0) || l < 0 || l > 40 || l > 0 && !came) return;
    var dark = d[2] === true, other = dark !== toldDark;
    toldDark = dark;
    if (l !== level || !!d[1] !== media) setTo(l, !!d[1]); else if (other) recheckSoon();
  }
  // A question that waits keeps all that the frame has in memory, so a frame that goes away says
  // so, and doesn't ask again. (One that has no script of its own can't say it: every now and
  // then the shell answers all, and those that are still there ask again.)
  var ID = Math.random().toString(36).slice(2), question = 0;
  function askShell() {
    if (!document.defaultView) return;
    var n = ++question;
    function again() { if (n === question) askShell(); }
    shell.postMessage([level, media ? 1 : 0, ID].join()).then(function (now) {
      if (n !== question) return;
      if (!/^\d+,[01]$/.test(now)) return setTimeout(again, 1000);
      now = now.split(",");
      if (+now[0] !== level || (now[1] === "1") !== media) setTo(+now[0], now[1] === "1");
      askShell();
    }, function () { setTimeout(again, 1000); });
  }
  if (shell) {
    window.addEventListener("pagehide", function () { question++; shell.postMessage("bye," + ID).catch(function () {}); });
    window.addEventListener("pageshow", function (e) { if (e.persisted) askShell(); }); // (gone back to)
  }

  // Paper stays as white as the page is.
  window.addEventListener("beforeprint", function () { if (level > 0) atOnce(restore); });
  window.addEventListener("afterprint", function () { if (level > 0) atOnce(run); });

  run();
  if (shell) askShell();
  // (later, so that a frame in which no script may run doesn't: a message would only wake up
  // what it had begun)
  else if (framed) setTimeout(function () { above.postMessage({ wlDim: "?" }, "*"); }, 0);
  document.addEventListener("DOMContentLoaded", function () { loaded = 1; if (obs) soon(); });
  window.addEventListener("load", function () { loaded = 2; if (obs) soon(); });
})();
