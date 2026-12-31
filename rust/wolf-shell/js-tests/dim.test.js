// Runs the REAL assets/dim.js against a small fake page that logs every style read
// and write. Run with:
//   node --test rust/wolf-shell/js-tests/dim.test.js
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(path.join(__dirname, "..", "assets", "dim.js"), "utf8");
const WHITE = "rgb(255, 255, 255)", DARK = "rgb(20, 20, 20)", CLEAR = "rgba(0, 0, 0, 0)";
const YELLOW = "rgb(255, 204, 0)", RED = "rgb(255, 0, 51)";

function page(opts = {}) {
  const log = [], els = [], extra = [], frames = [], unguarded = [], timers = [], docListeners = [], winListeners = {};
  let observer = null;
  class CSSStyleSheet {
    constructor() { this.text = ""; this.cssRules = []; }
    replaceSync(t) { this.text = t; this.cssRules = []; }
    insertRule(r) { this.cssRules.push(r); }
    deleteRule(i) { this.cssRules.splice(i, 1); }
  }
  // "*", tag names, "[attr]" and lists of those are all the selectors dim.js uses.
  const matching = (list, q) => (q === "*" ? list : list.filter((e) => q.split(",").some((a) => (a[0] === "[" ? e.hasAttribute(a.slice(1, -1)) : e.tagName === a))));
  const inside = (e) => e.kids.reduce((all, k) => all.concat(k, inside(k)), []);
  function el(tag, bg, parent) {
    const attrs = new Map(), styles = new Map();
    const e = {
      nodeType: 1, tagName: tag, localName: tag.toLowerCase(), isConnected: true, bg, kids: [], get children() { return e.kids; },
      getElementsByTagName: () => inside(e), getRootNode: () => document,
      hasAttribute: (n) => attrs.has(n), getAttribute: (n) => (attrs.has(n) ? attrs.get(n) : null),
      setAttribute: (n, v) => attrs.set(n, String(v)), removeAttribute: (n) => attrs.delete(n),
      querySelectorAll: (q) => matching(inside(e), q), parentElement: parent || null,
      closest: (q) => { for (let x = e; x; x = x.parentElement) if (matching([x], q).length) return x; return null; },
      getBoundingClientRect: () => ({ width: e.size ? e.size[0] : 0, height: e.size ? e.size[1] : 0 }),
      inline: (p) => styles.get(p),
      style: {
        getPropertyValue: (p) => (styles.has(p) ? styles.get(p) : ""),
        getPropertyPriority: (p) => (styles.has(p) ? "important" : ""), // (only dim.js sets any here)
        setProperty: (p, v) => {
          log.push("w");
          if (!fadesOff()) unguarded.push(p);
          if (p === "background-color") e.fadeFrom = null;
          styles.set(p, v);
        },
        // An element with its own background fade starts one, from our color, when ours comes off.
        removeProperty: (p) => { if (e.fades && p === "background-color" && styles.has(p)) e.fadeFrom = styles.get(p); styles.delete(p); },
      },
      inlineBg: () => styles.get("background-color"),
      getAnimations: () => (e.fadeFrom ? [{ transitionProperty: "background-color", effect: { getKeyframes: () => [{ backgroundColor: e.fadeFrom }, { backgroundColor: e.bg }] } }] : []),
    };
    els.push(e);
    if (parent) parent.kids.push(e);
    return e;
  }
  const html = el("HTML", CLEAR), head = el("HEAD", CLEAR, html), body = el("BODY", opts.bodyBg || WHITE, html);
  const blocks = [];
  for (let i = 0; i < (opts.blocks || 2000); i++) blocks.push(el("DIV", i % 10 === 0 ? DARK : WHITE, body));
  const document = {
    nodeType: 9, readyState: "complete", documentElement: html, head, body,
    adoptedStyleSheets: [],
    querySelector: () => null,
    querySelectorAll: (q) => matching(els.filter((e) => e.isConnected), q),
    getElementById: (id) => extra.find((x) => x.id === id) || null,
    createElementNS: () => ({}), // (what tests if the page is drawn on something dark)
    defaultView: {},
    addEventListener: (type, fn, capture) => docListeners.push({ type, fn, capture }),
  };
  const sheetText = () => document.adoptedStyleSheets.map((s) => s.text).join("\n");
  const fadesOff = () => /^\*, .*transition-duration: 0s !important/m.test(sheetText());
  const ctx = {
    document, CSSStyleSheet, length: 0, location: { origin: "https://example.com" }, WL_PORT: 8090, WL_DIM: opts.level || 0, WL_DIM_MEDIA: !!opts.media,
    getComputedStyle: (e, ps) => {
      log.push("r");
      if (ps) return e.before && ps === "::before" ? { content: '""', backgroundColor: e.before, backgroundImage: "none" } : { content: "none", backgroundColor: CLEAR, backgroundImage: "none" };
      const cs = { backgroundColor: e.fadeFrom || e.inlineBg() || e.bg, backgroundImage: "none", colorScheme: "normal", transitionDuration: e.fades ? "0.2s" : "0s", borderWidth: e.line ? "1px 0px 0px" : "0px" };
      if (e.line) Object.assign(cs, { borderTopWidth: "1px", borderRightWidth: "0px", borderBottomWidth: "0px", borderLeftWidth: "0px", borderTopColor: e.inline("border-top-color") || e.line });
      return Object.assign(cs, e.paint && { fill: e.inline("fill") || e.paint.fill || "none", stroke: e.inline("stroke") || e.paint.stroke || "none", stopColor: e.inline("stop-color") || e.paint.stop, opacity: "1", fillOpacity: "1", strokeOpacity: "1" });
    },
    MutationObserver: function (cb) { observer = { cb }; this.observe = () => {}; this.disconnect = () => { observer = null; }; this.takeRecords = () => []; },
    requestAnimationFrame: (f) => frames.push(f), cancelAnimationFrame: () => { frames.length = 0; },
    setTimeout: (f) => timers.push(f), clearTimeout() {}, setInterval() {}, clearInterval() {},
    addEventListener: (type, fn) => { winListeners[type] = fn; },
  };
  ctx.window = ctx.parent = ctx;
  if (opts.above) ctx.parent = opts.above;
  if (opts.port) ctx.webkit = { messageHandlers: { wlDim: opts.port } };
  vm.createContext(ctx);
  vm.runInContext(src, ctx);
  return {
    ctx, log, body, blocks, fadesOff, frames, unguarded, winListeners,
    add(bg) { const e = el("DIV", bg, body); observer.cb([{ type: "childList", target: body, addedNodes: [e] }]); return e; },
    inside: (parent, bg) => el("DIV", bg, parent),
    // An <svg>, or a shape in one: size [w, h], paint { fill, stroke, stop }.
    svg(parent, tag, size, paint, id) {
      const e = el(tag, CLEAR, parent), owner = parent.closest("svg");
      Object.assign(e, { namespaceURI: "http://www.w3.org/2000/svg", ownerSVGElement: owner, size, paint });
      if (id) extra.push(Object.assign(e, { id }));
      return e;
    },
    // The page changed an attribute of an element (its class, unless another is named).
    changed(e, name = "class", oldValue = null) { observer.cb([{ type: "attributes", target: e, attributeName: name, oldValue }]); },
    rules: () => document.adoptedStyleSheets.flatMap((s) => s.cssRules),
    addNode(n) { observer.cb([{ type: "childList", target: html, addedNodes: [n] }]); },
    // A stylesheet finished loading (the load event reaches the document's capture listener).
    sheetLoaded() { docListeners.filter((l) => l.type === "load" && l.capture).forEach((l) => l.fn({ target: { nodeType: 1, tagName: "LINK", rel: "stylesheet" } })); },
    pending: () => timers.length + frames.length,
    nextFrame() { const f = frames.splice(0); f.forEach((fn) => fn()); },
    runAll() { while (timers.length || frames.length) { timers.splice(0).forEach((fn) => fn()); frames.splice(0).forEach((fn) => fn()); } },
    dimmedCount: () => blocks.filter((b) => b.hasAttribute("data-wl-dim")).length,
    mediaCss: () => (/:where\([^}]*\{ filter[^}]*\}/.exec(sheetText()) || [])[0],
  };
}

test("turning dimming on changes the whole page at once: every style is read first, then everything is written", () => {
  const p = page();
  p.ctx.__wlDim(20);
  assert.strictEqual(p.dimmedCount(), 1800, "all 1800 light blocks dimmed in the same call");
  assert.strictEqual(p.frames.length, 0, "nothing left for a later frame");
  assert.match(p.log.join(""), /^r+w+$/, "no read after the first write, so the browser lays out once and paints once");
  assert.strictEqual(p.blocks[1].inlineBg(), "rgba(204,204,204,1)", "white at 20%");
  assert.strictEqual(p.blocks[0].inlineBg(), undefined, "dark backgrounds untouched");
  assert.deepStrictEqual(p.unguarded, [], "the site's own fades are off while colors change, so nothing eases in late");
  assert.ok(!p.fadesOff(), "and back on afterwards");
});

test("changing strength re-dims everything in the same call", () => {
  const p = page({ level: 20 });
  assert.strictEqual(p.blocks[1].inlineBg(), "rgba(204,204,204,1)");
  p.ctx.__wlDim(40);
  assert.strictEqual(p.blocks[1].inlineBg(), "rgba(153,153,153,1)");
  assert.strictEqual(p.dimmedCount(), 1800);
  p.ctx.__wlDim(0);
  assert.strictEqual(p.dimmedCount(), 0, "off: every background restored");
  assert.strictEqual(p.blocks[1].inlineBg(), undefined);
});

test("new content is dimmed before the next frame is drawn", () => {
  const p = page({ level: 20, blocks: 3 });
  const late = p.add(WHITE);
  assert.strictEqual(p.frames.length, 1, "handled in the next animation frame, before paint");
  p.nextFrame();
  assert.ok(late.hasAttribute("data-wl-dim"));
});

test("content a late stylesheet turns white is dimmed again (GitHub loads styles piece by piece)", () => {
  const p = page({ level: 20, blocks: 4 });
  const late = p.blocks[3];
  late.bg = CLEAR;                       // unstyled when the page was first checked
  p.ctx.__wlDim(20);
  assert.ok(!late.hasAttribute("data-wl-dim"));
  late.bg = WHITE;                       // its stylesheet arrives and paints it white
  p.unguarded.length = 0;
  p.sheetLoaded();
  p.runAll();
  assert.strictEqual(late.inlineBg(), "rgba(204,204,204,1)", "checked again once the stylesheet loaded");
  assert.deepStrictEqual(p.unguarded, [], "with the site's fades paused, so a color still fading in isn't skipped");
  assert.strictEqual(p.pending(), 0, "the pause itself doesn't start another check");

  const q = page({ level: 20, blocks: 4 });
  q.blocks[3].bg = CLEAR;
  q.ctx.__wlDim(20);
  q.blocks[3].bg = WHITE;
  q.addNode({ nodeType: 1, tagName: "STYLE", id: "", querySelectorAll: () => [] });
  q.runAll();
  assert.ok(q.blocks[3].hasAttribute("data-wl-dim"), "a <style> the page adds counts too");
});

test("WolfLite's own style tags and dimming off never start a recheck", () => {
  const p = page({ level: 20, blocks: 3 });
  p.nextFrame();
  p.addNode({ nodeType: 1, tagName: "STYLE", id: "wl-dim-style", querySelectorAll: () => [] });
  p.nextFrame();
  assert.strictEqual(p.pending(), 0, "our own <style> is not a reason to check the page");
  const q = page({ level: 0, blocks: 3 });
  q.sheetLoaded();
  assert.strictEqual(q.pending(), 0, "nothing to do while dimming is off");
});

test("images and videos are only dimmed when chosen, by the same strength", () => {
  const p = page({ level: 20, blocks: 3 });
  assert.strictEqual(p.mediaCss(), undefined, "off by default");
  p.ctx.__wlDim(20, true);
  assert.match(p.mediaCss(), /:where\(img, video, canvas\) \{ filter: brightness\(0\.8\); \}/);
  p.ctx.__wlDim(35);
  assert.match(p.mediaCss(), /brightness\(0\.65\)/, "follows the strength, and the choice is kept");
  p.ctx.__wlDim(0);
  assert.strictEqual(p.mediaCss(), undefined, "dimming off: images back to normal");
  const q = page({ level: 20, media: true, blocks: 3 });
  assert.match(q.mediaCss(), /brightness\(0\.8\)/, "a new page starts with the saved choice");
});

test("a dimmed element follows the page: YouTube's seek-bar dot is yellow during an ad and red again after", () => {
  const p = page({ blocks: 50 });
  const player = p.inside(p.body, DARK), dot = p.inside(player, YELLOW);
  p.ctx.__wlDim(20);
  assert.strictEqual(dot.inlineBg(), "rgba(211,169,0,1)", "the ad's yellow, dimmed");
  dot.bg = RED;                           // the ad ends: the player loses its ad class, and the dot is red again
  p.log.length = 0;
  p.changed(player);
  p.nextFrame();
  assert.strictEqual(dot.inlineBg(), undefined, "our yellow is gone, and red is dark enough to leave alone");
  assert.ok(!dot.hasAttribute("data-wl-dim"));
  assert.ok(p.log.length < 20, "only what is inside the player was looked at, not the whole page");
  dot.bg = YELLOW;                        // the next ad
  p.changed(player);
  p.nextFrame();
  assert.strictEqual(dot.inlineBg(), "rgba(211,169,0,1)", "and it is dimmed again when it turns light again");
  assert.strictEqual(p.pending(), 0);

  const q = page({ level: 20, blocks: 3 });
  q.blocks[1].bg = DARK;                  // any attribute can carry a state (selected, aria-current, data-state)
  q.changed(q.blocks[1], "aria-selected");
  q.nextFrame();
  assert.strictEqual(q.blocks[1].inlineBg(), undefined);
  q.changed(q.blocks[2], "style");
  q.changed(q.blocks[2], "data-wl-dim");
  assert.strictEqual(q.pending(), 0, "our own marks and inline styles never start a check");
});

test("checking a dimmed element again never dims our own color a second time, even on a site that fades its backgrounds", () => {
  const p = page({ level: 20, blocks: 3 });
  const b = p.blocks[1];
  b.fades = true;                         // transition: background-color .2s
  for (let i = 0; i < 3; i++) { p.changed(b); p.nextFrame(); }
  assert.strictEqual(b.inlineBg(), "rgba(204,204,204,1)", "still white at 20%, read as the color the fade ends on");
  b.before = WHITE;                       // a ::before with its own background gets a rule
  p.changed(b);
  p.nextFrame();
  assert.strictEqual(p.rules().length, 1);
  for (let i = 0; i < 3; i++) { p.changed(b); p.nextFrame(); }
  assert.strictEqual(p.rules().length, 1, "and checking again adds no more rules");
  assert.ok(b.hasAttribute("data-wl-dim-p"));
});

test("a change high up in a big page is checked a few hundred elements a frame, and a late stylesheet rechecks what is dimmed", () => {
  const p = page({ level: 20, blocks: 1000 });
  p.blocks[1].bg = DARK;
  p.blocks[999].bg = DARK;
  p.changed(p.body);
  p.nextFrame();
  assert.strictEqual(p.blocks[1].inlineBg(), undefined, "the first ones in the same frame");
  assert.ok(p.blocks[999].inlineBg(), "the rest in the frames after");
  assert.strictEqual(p.frames.length, 1);
  p.runAll();
  assert.strictEqual(p.blocks[999].inlineBg(), undefined);
  assert.strictEqual(p.dimmedCount(), 898, "everything else is still dimmed");

  p.blocks[2].bg = DARK;                  // no element changed: a stylesheet that arrived late repainted it
  p.sheetLoaded();
  p.runAll();
  assert.strictEqual(p.blocks[2].inlineBg(), undefined);
  p.ctx.__wlDim(0);
  assert.ok(!p.blocks[3].hasAttribute("data-wl-dim-w") && !p.blocks[3].hasAttribute("data-wl-dim"), "off: nothing of ours is left on the page");
});

test("newer color formats are read too: a mixed color is reported as color(srgb ...)", () => {
  const p = page({ blocks: 3 });
  p.blocks[1].bg = "color(srgb 0.95 0.96 0.95)";
  p.blocks[2].bg = "color(srgb 0.95 0.96 0.95 / 0.3)";
  p.blocks[0].bg = "color(srgb 0.05 0.06 0.05)";
  p.ctx.__wlDim(20);
  assert.strictEqual(p.blocks[1].inlineBg(), "rgba(194,196,194,1)");
  assert.strictEqual(p.blocks[2].inlineBg(), undefined, "mostly see-through: left alone, as rgba() is");
  assert.strictEqual(p.blocks[0].inlineBg(), undefined, "dark: left alone");
});

test("a big drawing used as the background is dimmed (GitHub's home page), icons and small details are not", () => {
  const p = page({ blocks: 1 });
  const PALE = "rgb(242, 245, 243)", grid = p.svg(p.body, "svg", [1400, 800]);
  const defs = p.svg(grid, "defs"), fade = p.svg(defs, "linearGradient", null, {}, "fade"), stop = p.svg(fade, "stop", null, { stop: PALE });
  const back = p.svg(grid, "rect", [1400, 800], { fill: PALE }), over = p.svg(grid, "rect", [1400, 800], { fill: 'url("#fade")' });
  const lines = p.svg(grid, "path", [1400, 790], { stroke: "rgb(228, 235, 230)" }), square = p.svg(grid, "rect", [20, 20], { fill: WHITE });
  const icon = p.svg(p.body, "svg", [24, 24]), inIcon = p.svg(icon, "path", [24, 24], { fill: WHITE });
  p.ctx.__wlDim(20);
  assert.strictEqual(back.inline("fill"), "rgba(194,196,194,1)");
  assert.strictEqual(lines.inline("stroke"), "rgba(182,188,184,1)", "its lines stay darker than what they are drawn on");
  assert.strictEqual(stop.inline("stop-color"), "rgba(194,196,194,1)", "and the gradient laid over it");
  assert.strictEqual(over.inline("fill"), undefined, "which itself stays a gradient");
  assert.strictEqual(square.inline("fill"), undefined, "a small detail keeps its color");
  assert.strictEqual(inIcon.inline("fill"), undefined, "so does an icon");

  back.paint.fill = DARK;                 // the site recolors a shape we had dimmed
  p.changed(back, "fill");
  p.nextFrame();
  assert.strictEqual(back.inline("fill"), undefined, "a dimmed shape follows the page");
  assert.strictEqual(lines.inline("stroke"), "rgba(182,188,184,1)");
  p.changed(inIcon, "d");
  assert.strictEqual(p.pending(), 0, "an animated icon never starts a check");
  p.ctx.__wlDim(0);
  assert.ok(!lines.inline("stroke") && !stop.inline("stop-color") && !stop.hasAttribute("data-wl-dim-w"), "off: the drawing is as it was");
});

test("a drawing that only gets its size later is dimmed then", () => {
  const p = page({ level: 20, blocks: 1 });
  const grid = p.svg(p.body, "svg", [0, 0]), back = p.svg(grid, "rect", [0, 0], { fill: WHITE });
  p.ctx.__wlDim(20);
  assert.strictEqual(back.inline("fill"), undefined);
  grid.size = back.size = [1400, 800];
  p.changed(grid, "width");
  p.nextFrame();
  assert.strictEqual(back.inline("fill"), "rgba(204,204,204,1)");
});

test("light divider lines are dimmed with the page they are on, a white outline on something dark is not", () => {
  const p = page({ blocks: 2 });
  p.blocks[1].line = "rgb(228, 235, 230)";
  p.blocks[0].line = WHITE;               // blocks[0] is dark
  p.ctx.__wlDim(20);
  assert.strictEqual(p.blocks[1].inline("border-top-color"), "rgba(182,188,184,1)");
  assert.strictEqual(p.blocks[0].inline("border-top-color"), undefined);
  p.ctx.__wlDim(0);
  assert.strictEqual(p.blocks[1].inline("border-top-color"), undefined);
});

test("a site switching to its light look while you are on it is dimmed, all of it", () => {
  const p = page({ level: 20, blocks: 5, bodyBg: DARK });
  p.blocks.forEach((b) => { b.bg = DARK; });
  p.ctx.__wlDim(20);
  assert.strictEqual(p.dimmedCount(), 0);
  p.body.bg = WHITE;                      // the theme button: a class on <html>
  p.blocks.forEach((b) => { b.bg = WHITE; });
  p.changed(p.ctx.document.documentElement);
  p.runAll();
  assert.strictEqual(p.dimmedCount(), 5);
  p.changed(p.ctx.document.documentElement);
  p.nextFrame();
  assert.strictEqual(p.pending(), 0, "any other class on <html> costs nothing more");
});

test("colors a page writes into a style attribute are followed, other things it writes there are not", () => {
  const p = page({ level: 20, blocks: 3 });
  const b = p.blocks[0];                  // dark
  b.bg = WHITE;
  b.setAttribute("style", "transform: translate(3px); --x: 12px");
  p.changed(b, "style", "transform: translate(2px)");
  assert.strictEqual(p.pending(), 0, "moving an element costs nothing");
  b.setAttribute("style", "transform: translate(3px); background: #fff");
  p.changed(b, "style", "transform: translate(3px)");
  p.nextFrame();
  assert.strictEqual(b.inlineBg(), "rgba(204,204,204,1)");
  const root = p.ctx.document.documentElement;
  p.blocks[1].bg = DARK;
  root.setAttribute("style", "--bg: 17 17 17");
  p.changed(root, "style", "--bg: 255 255 255");
  p.runAll();
  assert.strictEqual(p.blocks[1].inlineBg(), undefined, "a theme kept in variables on <html>");
});

test("a color the page sets itself on something dimmed is never overwritten with an older one", () => {
  const p = page({ level: 20, blocks: 3 });
  const b = p.blocks[1], priority = b.style.getPropertyPriority;
  b.style.setProperty("background-color", RED); // as element.style.backgroundColor = ... does: ours is gone
  b.style.getPropertyPriority = () => "";
  p.ctx.__wlDim(0);
  assert.strictEqual(b.inlineBg(), RED);
  b.style.getPropertyPriority = priority;
});

test("a background a child has from its dimmed parent (inherit) is not dimmed twice", () => {
  const p = page({ level: 20, blocks: 2 });
  const child = p.inside(p.blocks[1], "rgba(204,204,204,1)");
  p.changed(child);
  p.nextFrame();
  assert.strictEqual(child.inlineBg(), undefined);
});

test("something that changes all the time on <html> is followed less and less often", () => {
  const p = page({ level: 20, blocks: 2000 }), root = p.ctx.document.documentElement;
  for (let i = 0; i < 4; i++) { p.changed(root, "data-scroll"); while (p.frames.length) p.nextFrame(); }
  p.log.length = 0;
  for (let i = 0; i < 100; i++) { p.changed(root, "data-scroll"); p.nextFrame(); }
  assert.strictEqual(p.log.length, 0, "not in every frame");
  assert.ok(p.pending() > 0, "but later");
});

test("the setting is passed on to the frames that ask for it, and to nobody else", () => {
  const p = page({ level: 20, blocks: 2 }), sent = [];
  const frame = { parent: vm.runInContext("window", p.ctx), postMessage: (m) => sent.push(JSON.stringify(m)) }, stranger = { parent: {}, postMessage: () => assert.fail("not one of its frames") };
  const say = (data, source) => p.winListeners.message({ data, source, stopImmediatePropagation() {} });
  say({ wlDim: "?" }, stranger);
  say({ wlDim: "?" }, frame);
  assert.deepStrictEqual(sent, ['{"wlDim":[20,false,false]}']);
  p.ctx.__wlDim(35, true);
  assert.strictEqual(sent[1], '{"wlDim":[35,true,false]}');
  say({ wlDim: [0, false] }, frame);
  assert.strictEqual(p.blocks[1].inlineBg(), "rgba(166,166,166,1)", "a frame can't change the page");
  frame.closed = true;
  p.ctx.__wlDim(20);
  assert.strictEqual(sent.length, 2, "one that is gone is forgotten");
});

test("a page can't do much to a frame with such a message", () => {
  const inFrame = (level) => {
    const above = { postMessage() {} }, p = page({ level, blocks: 2, above });
    p.say = (...d) => p.winListeners.message({ data: { wlDim: d }, source: above, stopImmediatePropagation() {} });
    p.runAll();
    return p;
  };
  const p = inFrame(20);
  p.say(100, true); p.say(41, false); p.say(20.5, false); p.say("30", false); p.say(-1, false);
  assert.strictEqual(p.blocks[1].inlineBg(), "rgba(204,204,204,1)", "only what the setting can be");
  p.say(40, false);
  assert.strictEqual(p.blocks[1].inlineBg(), "rgba(153,153,153,1)");
  p.say(0, false);
  assert.strictEqual(p.dimmedCount(), 0);
  const q = inFrame(0);
  q.say(30, false);
  assert.strictEqual(q.dimmedCount(), 0, "never turned on where the user has it off");
});

test("on Linux the shell answers when the setting is another one, and no message counts", async () => {
  const asked = [], port = { postMessage: (has) => new Promise((r) => asked.push([has, r])) };
  const p = page({ level: 20, blocks: 2, port }), rest = () => new Promise((r) => setImmediate(r));
  assert.match(asked[0][0], /^20,0,\w+$/);
  assert.strictEqual(p.winListeners.message, undefined);
  asked[0][1]("40,1");
  await rest();
  assert.strictEqual(p.blocks[1].inlineBg(), "rgba(153,153,153,1)");
  assert.match(p.mediaCss(), /brightness\(0\.6\)/);
  assert.match(asked[1][0], /^40,1,\w+$/, "and asks again with what it has now");
  p.log.length = 0;
  asked[1][1]("40,1");
  await rest();
  assert.strictEqual(asked.length, 3, "one that is answered only to see if it is still there asks again");
  assert.strictEqual(p.log.length, 0, "and changes nothing");
});

test("a frame that goes away tells the shell, and doesn't ask again until it is back", async () => {
  const asked = [], port = { postMessage: (has) => new Promise((r) => asked.push([has, r])) };
  const p = page({ level: 20, blocks: 2, port }), rest = () => new Promise((r) => setImmediate(r)), id = asked[0][0].split(",")[2];
  p.winListeners.pagehide();
  assert.strictEqual(asked[1][0], "bye," + id);
  asked[0][1]("20,0"); asked[1][1]("20,0");
  await rest();
  assert.strictEqual(asked.length, 2);
  p.winListeners.pageshow({ persisted: true });
  assert.strictEqual(asked[2][0], "20,0," + id);
  p.ctx.document.defaultView = null; // removed, and no script may say so
  asked[2][1]("20,0");
  await rest();
  assert.strictEqual(asked.length, 3);
});

test("a color with !important that the page sets stays, and one it puts back is known as ours", () => {
  const p = page({ level: 20, blocks: 3 }), b = p.blocks[1];
  const ours = b.inlineBg();
  b.style.setProperty("background-color", RED);  // (important: the fake page has nothing else)
  p.changed(b);
  p.nextFrame();
  assert.strictEqual(b.inlineBg(), RED);
  b.style.getPropertyPriority = () => "";
  b.style.setProperty("background-color", ours); // the end of a highlight: it puts back what it found
  p.ctx.__wlDim(0);
  assert.strictEqual(b.inlineBg(), undefined);
});

test("rules for looks that nothing has any more are taken out", () => {
  const p = page({ level: 20, blocks: 3 }), b = p.blocks[1];
  for (let i = 0; i < 500; i++) { b.before = `rgb(255, ${200 + i % 50}, ${200 + Math.floor(i / 50)})`; p.changed(b, "class" + i); p.nextFrame(); }
  assert.ok(p.rules().length <= 201, p.rules().length + " rules");
  assert.ok(p.rules().some((r) => r.includes(`"${b.getAttribute("data-wl-dim-p")}"`)), "its own is there");
});

test("paper stays white", () => {
  const p = page({ level: 20, blocks: 2 });
  p.winListeners.beforeprint();
  assert.strictEqual(p.dimmedCount(), 0);
  p.winListeners.afterprint();
  assert.strictEqual(p.dimmedCount(), 1);
});
