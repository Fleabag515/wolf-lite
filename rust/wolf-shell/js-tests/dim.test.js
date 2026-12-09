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
  const log = [], els = [], extra = [], frames = [], unguarded = [], timers = [], docListeners = [];
  let observer = null;
  // "*", "[attr]" and "[a],[b]" are all the selectors dim.js uses.
  const matching = (list, q) => (q === "*" ? list : list.filter((e) => q.split(",").some((a) => e.hasAttribute(a.slice(1, -1)))));
  const inside = (e) => e.kids.reduce((all, k) => all.concat(k, inside(k)), []);
  function el(tag, bg, parent) {
    const attrs = new Map(), styles = new Map();
    const e = {
      nodeType: 1, tagName: tag, isConnected: true, bg, kids: [],
      hasAttribute: (n) => attrs.has(n), getAttribute: (n) => (attrs.has(n) ? attrs.get(n) : null),
      setAttribute: (n, v) => attrs.set(n, String(v)), removeAttribute: (n) => attrs.delete(n),
      querySelectorAll: (q) => matching(inside(e), q),
      style: {
        getPropertyValue: (p) => (styles.has(p) ? styles.get(p) : ""),
        setProperty: (p, v) => {
          log.push("w");
          if (!extra.some((x) => /transition: none !important/.test(x.textContent))) unguarded.push(p);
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
    querySelectorAll: (q) => matching(els.filter((e) => e.isConnected), q),
    getElementById: (id) => extra.find((x) => x.id === id) || null,
    createElement: (tag) => {
      const x = { tag, id: "", textContent: "", sheet: { cssRules: [], insertRule(r) { this.cssRules.push(r); } } };
      x.remove = () => extra.splice(extra.indexOf(x), 1);
      return x;
    },
    addEventListener: (type, fn, capture) => docListeners.push({ type, fn, capture }),
  };
  head.appendChild = html.appendChild = (x) => extra.push(x);
  const ctx = {
    document, location: { origin: "https://example.com" }, WL_PORT: 8090, WL_DIM: opts.level || 0, WL_DIM_MEDIA: !!opts.media,
    getComputedStyle: (e, ps) => {
      log.push("r");
      if (ps) return e.before && ps === "::before" ? { content: '""', backgroundColor: e.before, backgroundImage: "none" } : { content: "none", backgroundColor: CLEAR, backgroundImage: "none" };
      return { backgroundColor: e.fadeFrom || e.inlineBg() || e.bg, backgroundImage: "none", colorScheme: "normal", transitionDuration: e.fades ? "0.2s" : "0s" };
    },
    MutationObserver: function (cb) { observer = { cb }; this.observe = () => {}; this.disconnect = () => { observer = null; }; },
    requestAnimationFrame: (f) => frames.push(f), cancelAnimationFrame: () => { frames.length = 0; },
    setTimeout: (f) => timers.push(f),
    addEventListener() {},
  };
  ctx.window = ctx;
  vm.createContext(ctx);
  vm.runInContext(src, ctx);
  return {
    ctx, log, body, blocks, extra, frames, unguarded,
    add(bg) { const e = el("DIV", bg, body); observer.cb([{ type: "childList", target: body, addedNodes: [e] }]); return e; },
    inside: (parent, bg) => el("DIV", bg, parent),
    // The page changed an attribute of an element (its class, unless another is named).
    changed(e, name = "class") { observer.cb([{ type: "attributes", target: e, attributeName: name }]); },
    rules: () => ((extra.find((x) => x.id === "wl-dim-style") || {}).sheet || { cssRules: [] }).cssRules,
    addNode(n) { observer.cb([{ type: "childList", target: html, addedNodes: [n] }]); },
    // A stylesheet finished loading (the load event reaches the document's capture listener).
    sheetLoaded() { docListeners.filter((l) => l.type === "load" && l.capture).forEach((l) => l.fn({ target: { tagName: "LINK", rel: "stylesheet" } })); },
    pending: () => timers.length + frames.length,
    nextFrame() { const f = frames.splice(0); f.forEach((fn) => fn()); },
    runAll() { while (timers.length || frames.length) { timers.splice(0).forEach((fn) => fn()); frames.splice(0).forEach((fn) => fn()); } },
    dimmedCount: () => blocks.filter((b) => b.hasAttribute("data-wl-dim")).length,
    mediaCss: () => (extra.find((x) => x.id === "wl-dim-media") || {}).textContent,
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
  assert.ok(!p.extra.some((x) => /transition/.test(x.textContent)), "and back on afterwards");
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
  assert.match(p.mediaCss(), /img, video, canvas \{ filter: brightness\(0\.80\) !important; \}/);
  p.ctx.__wlDim(35);
  assert.match(p.mediaCss(), /brightness\(0\.65\)/, "follows the strength, and the choice is kept");
  p.ctx.__wlDim(0);
  assert.strictEqual(p.mediaCss(), undefined, "dimming off: images back to normal");
  const q = page({ level: 20, media: true, blocks: 3 });
  assert.match(q.mediaCss(), /brightness\(0\.80\)/, "a new page starts with the saved choice");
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
