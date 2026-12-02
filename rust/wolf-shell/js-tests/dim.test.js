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

function page(opts = {}) {
  const log = [], els = [], extra = [], frames = [], unguarded = [];
  let observer = null;
  function el(tag, bg) {
    const attrs = new Map(), styles = new Map();
    const e = {
      nodeType: 1, tagName: tag, isConnected: true, bg,
      hasAttribute: (n) => attrs.has(n), getAttribute: (n) => (attrs.has(n) ? attrs.get(n) : null),
      setAttribute: (n, v) => attrs.set(n, String(v)), removeAttribute: (n) => attrs.delete(n),
      style: {
        getPropertyValue: (p) => (styles.has(p) ? styles.get(p) : ""),
        setProperty: (p, v) => {
          log.push("w");
          if (!extra.some((x) => /transition: none !important/.test(x.textContent))) unguarded.push(p);
          styles.set(p, v);
        },
        removeProperty: (p) => { styles.delete(p); },
      },
      inlineBg: () => styles.get("background-color"),
    };
    els.push(e);
    return e;
  }
  const html = el("HTML", CLEAR), head = el("HEAD", CLEAR), body = el("BODY", opts.bodyBg || WHITE);
  const blocks = [];
  for (let i = 0; i < (opts.blocks || 2000); i++) blocks.push(el("DIV", i % 10 === 0 ? DARK : WHITE));
  const attrSel = (q) => /^\[([\w-]+)\]$/.exec(q);
  const document = {
    nodeType: 9, readyState: "complete", documentElement: html, head, body,
    querySelectorAll: (q) => (q === "*" ? els.filter((e) => e.isConnected) : attrSel(q) ? els.filter((e) => e.hasAttribute(attrSel(q)[1])) : []),
    getElementById: (id) => extra.find((x) => x.id === id) || null,
    createElement: (tag) => {
      const x = { tag, id: "", textContent: "", sheet: { cssRules: [], insertRule(r) { this.cssRules.push(r); } } };
      x.remove = () => extra.splice(extra.indexOf(x), 1);
      return x;
    },
    addEventListener() {},
  };
  head.appendChild = html.appendChild = (x) => extra.push(x);
  const ctx = {
    document, location: { origin: "https://example.com" }, WL_PORT: 8090, WL_DIM: opts.level || 0, WL_DIM_MEDIA: !!opts.media,
    getComputedStyle: (e, ps) => {
      log.push("r");
      if (ps) return { content: "none", backgroundColor: CLEAR, backgroundImage: "none" };
      return { backgroundColor: e.inlineBg() || e.bg, backgroundImage: "none", colorScheme: "normal" };
    },
    MutationObserver: function (cb) { observer = { cb }; this.observe = () => {}; this.disconnect = () => { observer = null; }; },
    requestAnimationFrame: (f) => frames.push(f), cancelAnimationFrame: () => { frames.length = 0; },
    addEventListener() {},
  };
  ctx.window = ctx;
  vm.createContext(ctx);
  vm.runInContext(src, ctx);
  return {
    ctx, log, body, blocks, extra, frames, unguarded,
    add(bg) { const e = el("DIV", bg); observer.cb([{ type: "childList", addedNodes: [e] }]); return e; },
    nextFrame() { const f = frames.splice(0); f.forEach((fn) => fn()); },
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
