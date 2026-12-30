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
  if (window.__wlDim) return;
  var P = window.WL_PORT, ATTR = "data-wl-dim", ATTR_G = "data-wl-dim-g", ATTR_P = "data-wl-dim-p", pid = 0;
  // What is changed inline, each with the attribute that keeps the page's own inline value.
  var PROPS = { "background-color": ATTR, "background-image": ATTR_G, "fill": "data-wl-dim-f", "stroke": "data-wl-dim-s", "stop-color": "data-wl-dim-c", "box-shadow": "data-wl-dim-h", "filter": "data-wl-dim-m" };
  var BORDERS = ["top", "right", "bottom", "left"].map(function (s) { PROPS["border-" + s + "-color"] = "data-wl-dim-b" + s.charAt(0); return "border-" + s + "-color"; });
  function camel(p) { return p.replace(/-(\w)/g, function (m, l) { return l.toUpperCase(); }); }
  var CAMEL = {}, WIDTHS = BORDERS.map(function (p) { return camel(p.replace("color", "width")); });
  Object.keys(PROPS).forEach(function (p) { CAMEL[p] = camel(p); });
  // Every element dimmed at some point keeps WATCH, so it can be checked again later.
  var WATCH = "data-wl-dim-w", pseudoIds = {};
  var MARKS = Object.keys(PROPS).map(function (p) { return "[" + PROPS[p] + "]"; }).concat("[" + ATTR_P + "]").join(",");
  var SVG_NS = "http://www.w3.org/2000/svg", HTML_NS = "http://www.w3.org/1999/xhtml", BATCH = 300, SMALL = 100;
  var level = window.WL_DIM | 0, media = !!window.WL_DIM_MEDIA;
  // WolfLite's own pages are already themed.
  if (location.protocol === "wolf:" || String(window.origin).indexOf("wolf:") === 0 || location.origin === "http://127.0.0.1:" + P) { window.__wlDim = function () {}; return; }
  var SKIP = { IMG: 1, VIDEO: 1, CANVAS: 1, PICTURE: 1, SCRIPT: 1, STYLE: 1, NOSCRIPT: 1, SOURCE: 1, OBJECT: 1, EMBED: 1, HEAD: 1, META: 1, LINK: 1, TITLE: 1 };
  var MEDIA = { IMG: 1, VIDEO: 1, CANVAS: 1 };
  // In a frame nothing is painted behind the page: what the frame is on shows through.
  var framed = window.parent !== window;
  var obs = null, added = new Set(), changed = new Set(), stale = new Set(), frame = 0, surface = null;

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
    if (missing.length) root.adoptedStyleSheets = has.concat(missing);
  }
  function enter(root) {
    if (roots.has(root)) return;
    roots.add(root);
    adopt(root);
    if (obs) obs.observe(root, WHAT);
    // (so that a change around the component is followed into it)
    if (!root.host.isContentEditable) root.host.setAttribute(WATCH, "");
  }
  // Everything that matches, in shadow roots too.
  function all(q) {
    var found = [];
    roots.forEach(function (r) { found.push.apply(found, [].slice.call(r.querySelectorAll(q))); });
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
    if (root.querySelectorAll) [].forEach.call(root.querySelectorAll("*"), visit);
  }
  function up(el) { return el.parentElement || (el.parentNode && el.parentNode.host) || null; }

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
  // The page's own inline value is kept in an attribute. One set with var() in a shorthand
  // (background: var(--card)) can only be read, and put back, as that whole shorthand.
  function own(el, prop) {
    if (!el.hasAttribute("style")) return "";
    var s = el.style;
    var v = s.getPropertyValue(prop), names = v ? [] : ["background", "border-color", prop.replace(/-color$/, ""), "border"];
    for (var i = 0; i < names.length; i++) {
      if (names[i].slice(0, 6) !== prop.slice(0, 6)) continue;
      var whole = s.getPropertyValue(names[i]);
      if (/var\(/.test(whole)) { v = "@" + names[i] + ":" + whole; prop = names[i]; break; }
    }
    return v && v + (s.getPropertyPriority(prop) ? "!important" : "");
  }
  function mark(el, set) {
    var props = Object.keys(set).filter(function (p) { return !el.hasAttribute(PROPS[p]); });
    var olds = props.map(function (p) { return own(el, p); });
    props.forEach(function (p, i) {
      el.setAttribute(PROPS[p], olds[i]);
      el.style.setProperty(p, set[p], "important");
    });
    if (props.length) el.setAttribute(WATCH, "");
  }
  // Takes our colors off one element again, leaving the page's own.
  function unmark(el) {
    var s = el.style, whole = [];
    for (var prop in PROPS) {
      var o = el.getAttribute(PROPS[prop]);
      if (o === null) continue;
      el.removeAttribute(PROPS[prop]);
      if (!s.getPropertyPriority(prop)) continue; // the page has set it since
      var m = /^(?:@([\w-]+):)?([^]*?)(!important)?$/.exec(o);
      if (m[1]) { s.removeProperty(prop); whole.push(m); }
      else if (o) s.setProperty(prop, m[2], m[3] ? "important" : ""); else s.removeProperty(prop);
    }
    whole.forEach(function (m) { s.setProperty(m[1], m[2], m[3] ? "important" : ""); });
    el.removeAttribute(ATTR_P);
  }
  // A color that is still fading (the site's own transition) is read as the color it is
  // fading to. Taking our color off starts such a fade too, from our color to the
  // page's: read mid-fade, our own color would be dimmed a second time.
  function settled(el, cs, prop) {
    var key = CAMEL[prop], c = cs[key];
    if (cs.transitionDuration === "0s" || !el.getAnimations) return c;
    el.getAnimations().forEach(function (a) {
      var k = a.transitionProperty === prop && a.effect && a.effect.getKeyframes && a.effect.getKeyframes();
      if (k && k.length && k[k.length - 1][key]) c = k[k.length - 1][key];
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
      var css = "", c = dimLight(pc.backgroundColor), bi = pc.backgroundImage;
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
    if (!el.style) { // (plain XML, shown with a stylesheet)
      if (!el.hasAttribute(ATTR_P) && (c = dimLight(getComputedStyle(el).backgroundColor))) jobs.push({ el: el, set: {}, pseudo: [["", "background-color:" + c + "!important;"]] });
      return;
    }
    if (el.namespaceURI === SVG_NS) {
      // (what is inside an <svg> is looked at from its outermost <svg>)
      if (el.ownerSVGElement || el.tagName !== "svg") return;
      planSvg(el, jobs);
    }
    var cs = getComputedStyle(el), bi = cs.backgroundImage;
    if (CONTROLS[tag] && !el.hasAttribute(ATTR) && (v = isPlain(el, tag, cs))) {
      if (v === "dark" || el.hasAttribute(PROPS.filter) || isEdited(el)) return;
      job.set.filter = (cs.filter && cs.filter !== "none" ? cs.filter + " " : "") + "brightness(" + bright() + ")";
      jobs.push(job);
      return;
    }
    if (!el.hasAttribute(ATTR) && (c = dimLight(v = settled(el, cs, "background-color"))) && !inherited(el, v)) job.set["background-color"] = c;
    if (!el.hasAttribute(ATTR_G) && isGradient(bi)) {
      var g = dimGradient(bi);
      if (g !== bi) job.set["background-image"] = g;
    }
    // (text that is filled with a color or gradient is text)
    if ((job.set["background-color"] || job.set["background-image"]) && /text/.test(cs.webkitBackgroundClip || cs.backgroundClip)) job.set = {};
    if (cs.boxShadow && cs.boxShadow !== "none" && !el.hasAttribute(PROPS["box-shadow"]) && (c = dimShadow(cs.boxShadow)) !== cs.boxShadow) job.set["box-shadow"] = c;
    if (cs.borderWidth && cs.borderWidth !== "0px" && el.namespaceURI !== SVG_NS) planBorders(el, cs, job.set);
    if (!el.hasAttribute(ATTR_P)) {
      var ps = pseudoRules(el);
      if (ps.length) job.pseudo = ps;
    }
    if (!job.pseudo && !Object.keys(job.set).length || isEdited(el)) return;
    job.fades = cs.transitionDuration !== "0s";
    jobs.push(job);
  }
  // A field or button that the site left as the system draws it. Given a background it would
  // turn into the box with thick edges of the first browsers, so it gets a filter instead. To
  // know one, it is compared with a new one that the page's own styles don't reach.
  var CONTROLS = { INPUT: 1, SELECT: 1, TEXTAREA: 1, BUTTON: 1, PROGRESS: 1, METER: 1 }, plain = {};
  // ("light" or "dark", or nothing if it isn't. The color in a color field stays as it is.)
  function isPlain(el, tag, cs) {
    var type = el.type || "", drawn = cs.appearance || cs.webkitAppearance;
    if (type !== "file" && (!drawn || drawn === "none") || type === "image" || type === "hidden") return "";
    var key = [tag, type, el.disabled, el.multiple || el.size > 1, cs.colorScheme].join();
    var p = plain[key] || (plain[key] = plainLook(tag, type, el, cs.colorScheme));
    if (type === "color" && edges(cs) === p.edges) return "dark";
    return (tag === "PROGRESS" || tag === "METER" || /^(checkbox|radio|range|file)$/.test(type) || edges(cs) === p.edges) ? p.light : "";
  }
  function edges(cs) { return [cs.backgroundColor, cs.backgroundImage, cs.borderTopStyle, cs.borderTopWidth, cs.borderTopColor].join(); }
  function plainLook(tag, type, el, scheme) {
    var host = document.createElement("div"), one = document.createElement(tag), field = document.createElement("input");
    host.id = "wl-probe";
    host.style.cssText = "all:initial!important;position:absolute!important;visibility:hidden!important;color-scheme:" + scheme + "!important";
    if (tag === "INPUT") one.type = type;
    if (tag === "SELECT") { one.multiple = el.multiple; one.size = el.size; }
    one.disabled = el.disabled;
    var root = host.attachShadow({ mode: "closed" });
    root.appendChild(one);
    root.appendChild(field);
    document.documentElement.appendChild(host);
    var c = parse(getComputedStyle(field).backgroundColor), look = { light: c && lum(c) >= 0.4 ? "light" : "dark", edges: edges(getComputedStyle(one)) };
    host.remove();
    return look;
  }
  // Something in an editor, which is not the editor itself.
  function isEdited(el) { return el.isContentEditable && el !== document.body && el !== document.documentElement && !!el.parentElement && el.parentElement.isContentEditable; }
  // background: inherit, from a parent that is dimmed already.
  function inherited(el, color) { var p = el.parentElement; return !!p && p.hasAttribute(ATTR) && getComputedStyle(p).backgroundColor === color; }
  // A picture for which the site has a filter of its own (one that is inverted in its dark
  // look, say) keeps that, and is dimmed as well. The others have the rule in mediaRule().
  function planMedia(el, job, jobs) {
    var f = getComputedStyle(el).filter, ours = "brightness(" + bright() + ")";
    if (!f || f === ours || el.hasAttribute(PROPS.filter) || isEdited(el)) return;
    job.set.filter = f === "none" ? ours : f + " " + ours;
    jobs.push(job);
  }
  // Light lines between light parts. (A white outline on something dark is left alone, as text is.)
  function planBorders(el, cs, set) {
    var light = null;
    BORDERS.forEach(function (prop, i) {
      if (cs[WIDTHS[i]] === "0px" || el.hasAttribute(PROPS[prop])) return;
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
    var shapes = svg.querySelectorAll("rect,path,polygon,circle,ellipse");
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
      if (el.hasAttribute(PROPS[prop]) || cs[prop + "Opacity"] < 0.5) return;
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
      [].slice.call(def.querySelectorAll("rect,path,polygon,circle,ellipse"), 0, 50).forEach(function (el) { planPaint(el, ["fill", "stroke"], jobs); });
      return;
    }
    var stops = def.querySelectorAll("stop"), from = def.getAttribute("href") || def.getAttribute("xlink:href") || "";
    [].forEach.call(stops, function (el) {
      var c = !el.hasAttribute(PROPS["stop-color"]) && dimLight(settled(el, getComputedStyle(el), "stop-color"));
      if (c) jobs.push({ el: el, set: { "stop-color": c } });
    });
    if (!stops.length && from.charAt(0) === "#") planPaintServer(byId(def, from.slice(1)), jobs, depth + 1);
  }
  function apply(jobs) {
    jobs.forEach(function (j) {
      var el = j.el;
      if (el.style) mark(el, j.set);
      if (j.pseudo && !el.hasAttribute(ATTR_P)) {
        // One rule per look, shared by every element with that look, so checking an
        // element again never adds a rule.
        var key = j.pseudo.map(function (r) { return r[0] + "{" + r[1] + "}"; }).join(""), id = pseudoIds[key];
        if (!id) {
          id = pseudoIds[key] = String(++pid);
          if (!sheets.looks) css("looks", " ");
          j.pseudo.forEach(function (r) {
            try { sheets.looks.insertRule("[" + ATTR_P + '="' + id + '"]' + r[0] + "{" + r[1] + "}", sheets.looks.cssRules.length); } catch (e) {}
          });
        }
        el.setAttribute(ATTR_P, id);
        el.setAttribute(WATCH, "");
      }
    });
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
  // The page canvas is white when neither <html> nor <body> paints a background.
  function canvas() {
    var h = document.documentElement, b = document.body;
    if (framed || !h || h.hasAttribute(ATTR) || h.hasAttribute(ATTR_P) || (b && b.hasAttribute(ATTR))) return;
    var hs = getComputedStyle(h), bs = b && getComputedStyle(b);
    if (painted(hs.backgroundColor) || (bs && painted(bs.backgroundColor)) || isInverted() || darkCanvas()) return;
    var c = dimmed({ r: 255, g: 255, b: 255, a: 1 });
    // A picture or gradient on <body> fills the window only while <html> has nothing.
    var on = bs && bs.backgroundImage !== "none" && hs.backgroundImage === "none" ? b : h;
    if (on.style) mark(on, { "background-color": c }); else apply([{ el: on, set: {}, pseudo: [["", "background-color:" + c + "!important;"]] }]);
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
    if (!isInverted()) each(document, function (el) { plan(el, jobs); });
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
  function count(el) { return el.getElementsByTagName ? el.getElementsByTagName("*").length : 0; }
  // Whatever was dimmed in `el` (or is it), in shadow roots too, is to be checked again.
  function gather(el) {
    function add(d) { stale.add(d); if (d.shadowRoot) gather(d.shadowRoot); }
    if (el.nodeType === 1 && el.hasAttribute(WATCH)) add(el);
    if (el.querySelectorAll) [].forEach.call(el.querySelectorAll("[" + WATCH + "]"), add);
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
      if (step > 1) samples.set(d, styleOf(d));
    });
  }
  function styleOf(el) { return (el.getAttribute("style") || "").split(/; ?/).sort().join(";"); }
  function oftenChanged(el) { var o = often.get(el); return !!o && o.big && o.n > 3; }
  // While the page is still coming, its stylesheets may be on their way: nothing is shown
  // yet, and what a color will be isn't known.
  function waitsForStyle() {
    return document.readyState === "loading" && [].some.call(document.querySelectorAll('head link[rel~="stylesheet"]'), function (l) {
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
    if (document.readyState === "loading" && !document.body) return;
    if (waitsForStyle()) return soon();
    adopt(document); // (a site that sets its own adopted stylesheets throws ours out)
    var jobs = [], batch = [], drawings = new Set(), seen = new Set(), samples = new Map(), fresh = added.size > 0, inverted = isInverted();
    var root = changed.has(document.documentElement) || (document.body && changed.has(document.body));
    seenChanges(function () {
      if (frame) { cancelAnimationFrame(frame); frame = 0; } // (asked for by the last changes, which are in this one)
      changed.forEach(function (el) { if (el.isConnected) (oftenChanged(el) ? sample : gather)(el, samples); });
      if (loaded === 2) sample(document, samples);
      stale.forEach(function (el) {
        if (batch.length >= BATCH) return;
        stale.delete(el);
        if (el.isConnected) batch.push(el);
      });
      batch.forEach(unmark);
      // (a <body> can come later than the first look, or be replaced)
      if (surface === null || batch.indexOf(document.documentElement) >= 0 || added.has(document.body)) canvas();
      // (a shape is checked by checking the whole drawing it is in, once)
      var look = function (el) {
        if (seen.has(el) || inverted) return;
        seen.add(el);
        if (isInnerSvg(el)) drawings.add(outerSvg(el)); else plan(el, jobs);
      };
      batch.forEach(look);
      // What wasn't light before can be now, in what is inside too: all of it in a small
      // part of the page, else what is directly in it.
      changed.forEach(function (el) {
        if (!el.isConnected) return;
        look(el);
        if (isInnerSvg(el) || el.namespaceURI === SVG_NS) return;
        if (count(el) <= SMALL) each(el, look); else [].slice.call(el.children, 0, SMALL).forEach(look);
      });
      var walked = new Set(); // (while a page comes in, an element and all that is in it are each in `added`)
      added.forEach(function (n) { if (n.isConnected && !walked.has(n)) each(n, function (el) { walked.add(el); look(el); }); });
      // All is there: a last look at what isn't dimmed, and a sample of what is.
      if (loaded === 2) each(document, function (el) { if (!el.hasAttribute(WATCH) && !isInnerSvg(el)) look(el); });
      drawings.forEach(function (svg) { planSvg(svg, jobs); });
      changed.clear();
      added.clear();
      // The page's own background changed with a class or attribute on <html> or <body>: a
      // site switching between its dark and light looks, which recolors parts that weren't
      // light before too. So look at the whole page again.
      if (surface === null) surface = pageColor(jobs);
      else if (root && pageColor(jobs) !== surface) recheckSoon();
      apply(jobs);
      if (loaded) scrollbar();
      loaded = 0;
      if ([].some.call(Array.from(samples), function (s) { return !stale.has(s[0]) && styleOf(s[0]) !== s[1]; })) recheckSoon();
      // New content on a site that fades its backgrounds would fade from white.
      if (fresh) jobs.forEach(function (j) {
        if (j.fades) j.el.getAnimations().forEach(function (a) { if (PROPS[a.transitionProperty]) a.finish(); });
      });
    });
    if (stale.size) soon();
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
    if (recheckQueued || !obs || (document.readyState === "loading" && !document.body)) return;
    recheckQueued = true;
    setTimeout(function () {
      requestAnimationFrame(function again() {
        if (obs && waitsForStyle()) return requestAnimationFrame(again);
        recheckQueued = false;
        if (!obs) return;
        var t0 = Date.now();
        seenChanges(function () {
          roots.forEach(function (r) { if (r.host && !r.host.isConnected) roots.delete(r); else adopt(r); });
          atOnce(function () {
            all(MARKS).forEach(unmark);
            stale.clear();
            added.clear();
            changed.clear();
            canvas();
            scan();
            scrollbar();
          });
        });
        lastCheck = Date.now();
        lastCheckMs = lastCheck - t0;
      });
    }, Math.max(0, lastCheck + Math.max(250, lastCheckMs * 4) - Date.now()));
  }
  // WolfLite's own <style> elements (ids starting wl-) don't count.
  function isPageStyle(n) { return n.nodeType === 1 && n.tagName === "STYLE" && String(n.id || "").indexOf("wl-") !== 0; }
  function isSheetLink(n) { return n.nodeType === 1 && n.tagName === "LINK" && /stylesheet/i.test(n.rel || ""); }
  document.addEventListener("load", function (e) { if (e.target && isSheetLink(e.target)) recheckSoon(); }, true);
  document.addEventListener("error", function (e) { if (e.target && e.target.tagName === "LINK") failed.add(e.target); }, true);

  // The colors in a style attribute. Sites that animate do so by writing other things there
  // (or a variable with a size or a number) all the time.
  function colorsIn(style) {
    if (!style || !/--|back|bord|fill|stro|stop|shad/.test(style)) return "";
    return style.split(";").filter(function (d) {
      return /^\s*(background(?!-pos|-size)|border(?!-rad|-sp)|fill|stroke(?!-)|stop-color|box-shadow)|^\s*--[^:]+:\s*(#|rgb|hsl|hwb|ok|lab|lch|color|light-|var|\w+-gradient|[a-z]+\s*$|[\d.]+%?([ ,]+[\d.]+%?){2}\s*$)/i.test(d);
    }).join(";");
  }
  // An element with a lot in it that keeps changing (a scroll position written on <html>) is
  // followed less and less often, up to every 2 s, until it has been quiet for a while.
  var often = new WeakMap(), waiting = new Set();
  function noteChange(el) {
    var o = often.get(el), now = Date.now();
    if (!o || now - o.at > 3000) often.set(el, o = { n: 0, at: 0, big: count(el) > SMALL });
    var next = o.at + (o.n < 3 || !o.big ? 0 : Math.min(2000, 100 << Math.min(o.n - 3, 5)));
    if (o.n > 2 && stale.size) next = Math.max(next, now + 500); // (still busy with the last one)
    if (now >= next) { o.n++; o.at = now; changed.add(el); soon(); return; }
    if (waiting.has(el)) return;
    waiting.add(el);
    setTimeout(function () { waiting.delete(el); if (obs && el.isConnected) noteChange(el); }, next - now);
  }
  var WHAT = { childList: true, subtree: true, attributes: true, attributeOldValue: true };
  function noteAll(muts) {
    var restyled = false;
    muts.forEach(function (m) {
      var t = m.target;
      if (m.type === "attributes") {
        var a = m.attributeName || "";
        if (a.indexOf("data-wl-") === 0) return;
        if (a === "style") {
          var now = colorsIn(t.getAttribute("style"));
          if (now === colorsIn(m.oldValue)) return;
          // (a color in a variable can be used anywhere)
          if (/--/.test(now + colorsIn(m.oldValue)) && (t === document.documentElement || t === document.body)) restyled = true;
        }
        if (isSheetLink(t) || isPageStyle(t)) { restyled = true; return; }
        // inside a drawing only shapes we dimmed (sites animate thousands of others)
        if (!isInnerSvg(t) || t.hasAttribute(WATCH)) noteChange(t);
      } else {
        // (a <style> in a shadow root only counts there)
        var inShadow = function () { var r = t.getRootNode && t.getRootNode(); if (!r || !r.host) return false; added.add(r); return true; };
        if (isPageStyle(t) && !inShadow()) restyled = true;
        m.addedNodes.forEach(function (n) { if (n.nodeType === 1) { added.add(n); if (isPageStyle(n) && !inShadow()) restyled = true; } });
        if (m.removedNodes) m.removedNodes.forEach(function (n) { if (isPageStyle(n) || isSheetLink(n)) restyled = true; });
      }
    });
    if (added.size) soon();
    if (restyled) recheckSoon();
  }
  // Runs fn, which changes the page, without taking its changes for the page's own.
  function seenChanges(fn) {
    if (obs) noteAll(obs.takeRecords());
    fn();
    if (obs) obs.takeRecords();
  }
  function watch() {
    if (obs) return;
    obs = new MutationObserver(noteAll);
    roots.forEach(function (r) { obs.observe(r, WHAT); });
  }
  // What a page's style does by itself, without a change in the page: the mouse over a row,
  // a field you type in, a button that stays pressed, a wider window, the system's dark look.
  function chain(el) { var c = []; for (; el; el = up(el)) c.push(el); return c; }
  function pointed(e) {
    if (!obs) return;
    var to = chain(e.composedPath()[0]), from = e.relatedTarget ? chain(e.relatedTarget) : [];
    // The part that the mouse went into and the one it left: the biggest around it that is small.
    [[to, from], [from, to]].forEach(function (p) {
      var el = p[0].filter(function (x) { return x.nodeType === 1 && p[1].indexOf(x) < 0 && count(x) <= SMALL; }).pop();
      if (el) { changed.add(el); soon(); }
    });
  }
  function used(e) {
    var t = obs && e.composedPath()[0];
    if (!t || t.nodeType !== 1) return;
    changed.add((e.type === "change" && up(t)) || t);
    soon();
  }
  document.addEventListener("mouseover", pointed, { capture: true, passive: true });
  ["focusin", "focusout", "change"].forEach(function (t) { document.addEventListener(t, used, { capture: true, passive: true }); });
  var resized = 0;
  window.addEventListener("resize", function () { clearTimeout(resized); resized = setTimeout(recheckSoon, 150); });
  if (window.matchMedia) matchMedia("(prefers-color-scheme: dark)").addEventListener("change", recheckSoon);

  function restore() {
    if (obs) { obs.disconnect(); obs = null; }
    if (frame) { cancelAnimationFrame(frame); frame = 0; }
    added.clear();
    changed.clear();
    stale.clear();
    all(MARKS).forEach(unmark);
    all("[" + WATCH + "]").forEach(function (el) { el.removeAttribute(WATCH); });
    ["looks", "bar", "media"].forEach(function (n) { css(n, ""); });
    roots = new Set([document]);
    bar = false;
    pseudoIds = {};
    surface = null;
  }
  function run() {
    mediaRule();
    if (!(level > 0)) return;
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
  function atOnce(fn) {
    css("still", "*, *::before, *::after { transition: none !important; }");
    fn();
    if (document.body) void document.body.offsetWidth; // apply the new colors while transitions are off
    css("still", "");
  }
  // Turning on, off, or changing strength: undo and redo in the same task, so no frame
  // is drawn in between.
  window.__wlDim = function (l, m) {
    level = window.WL_DIM = l | 0;
    if (m !== undefined) media = window.WL_DIM_MEDIA = !!m;
    atOnce(function () { restore(); run(); });
    tell();
  };
  // The shell only reaches the page itself, so each page passes the setting on to its frames,
  // and a new frame asks for it. (Nothing but the setting is in there, and any page may know it.)
  function tell() { for (var i = 0; i < window.length; i++) window[i].postMessage({ wlDim: [level, media] }, "*"); }
  window.addEventListener("message", function (e) {
    var d = e.data && e.data.wlDim;
    if (!d) return;
    e.stopImmediatePropagation();
    if (d === "?") { if (e.source) e.source.postMessage({ wlDim: [level, media] }, "*"); }
    else if (framed && e.source === window.parent && d[0] >= 0 && d[0] <= 100 && (d[0] !== level || d[1] !== media)) window.__wlDim(d[0], d[1]);
  }, true);
  if (framed) window.parent.postMessage({ wlDim: "?" }, "*");

  // Paper stays as white as the page is.
  window.addEventListener("beforeprint", function () { if (level > 0) atOnce(restore); });
  window.addEventListener("afterprint", function () { if (level > 0) atOnce(run); });

  run();
  document.addEventListener("DOMContentLoaded", function () { loaded = 1; if (obs) soon(); });
  window.addEventListener("load", function () { loaded = 2; if (obs) soon(); });
})();
