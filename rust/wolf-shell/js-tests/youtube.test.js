// Runs the REAL assets/youtube.js in a sandbox with a fake document. Run with:
//   node --test rust/wolf-shell/js-tests/youtube.test.js
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(path.join(__dirname, "..", "assets", "youtube.js"), "utf8");
const tick = () => new Promise((r) => setImmediate(() => setImmediate(r)));

function page(href, saved) {
  const attrs = new Set(), appended = [];
  const root = {
    toggleAttribute: (n, on) => (on ? attrs.add(n) : attrs.delete(n)),
    hasAttribute: (n) => attrs.has(n),
    setAttribute: (n) => attrs.add(n), removeAttribute: (n) => attrs.delete(n),
    appendChild: (e) => { e.isConnected = true; appended.push(e); }, append: (e) => appended.push(e),
  };
  const document = {
    documentElement: root, addEventListener() {}, querySelector: () => null, getElementById: () => null,
    createElement: (tag) => ({ tag, textContent: "", isConnected: false }),
  };
  // A media element whose real volume we can inspect.
  function HTMLMediaElement() { this._v = 1; }
  Object.defineProperty(HTMLMediaElement.prototype, "volume", {
    configurable: true, enumerable: true,
    get() { return this._v; },
    set(v) { if (!(v >= 0 && v <= 1)) throw new RangeError("IndexSizeError"); this._v = v; },
  });
  const u = new URL(href);
  const calls = [];
  const ctx = {
    document, location: { hostname: u.hostname, pathname: u.pathname }, HTMLMediaElement, MutationObserver: function () {},
    addEventListener() {}, Promise, Object, Math, Number, JSON, URL, setTimeout: () => 0,
    __wlApi: (p) => { calls.push(p); return Promise.resolve(saved || null); },
  };
  ctx.window = ctx;
  vm.createContext(ctx);
  vm.runInContext(src, ctx);
  return { ctx, attrs, calls, css: () => (appended.find((e) => e.tag === "style" && e.id === "wl-youtube") || {}).textContent || "" };
}

test("does nothing outside YouTube", () => {
  const p = page("https://example.com/");
  assert.strictEqual(p.ctx.__wlYT, undefined);
  assert.strictEqual(p.calls.length, 0);
});

test("fixed layout: default grid of 5 and clutter hidden from the first paint, then saved settings apply", async () => {
  const p = page("https://www.youtube.com/", { layout: true, columns: 4, hide_shorts: false, click: "popout" });
  assert.match(p.css(), /--ytd-rich-grid-items-per-row: 5 !important/);
  assert.match(p.css(), /ytd-reel-shelf-renderer/);
  assert.deepStrictEqual(p.calls, ["/api/youtube"]);
  await tick();
  assert.match(p.css(), /items-per-row: 4 !important/);
  assert.doesNotMatch(p.css(), /ytd-reel-shelf-renderer/, "Shorts shown when the user turned hiding off");
  assert.ok(p.attrs.has("data-ytx-mini"), "pop-out mode reaches the click handler");
});

test("live updates: turning the layout off removes the grid and hiding; open-video mode clears pop-out", () => {
  const p = page("https://www.youtube.com/");
  p.ctx.__wlYT({ layout: false, click: "video" });
  assert.doesNotMatch(p.css(), /items-per-row/);
  assert.doesNotMatch(p.css(), /ytd-reel-shelf-renderer/);
  assert.ok(!p.attrs.has("data-ytx-mini"));
  p.ctx.__wlYT({ columns: 99 });
  assert.match(p.css(), /items-per-row: 8 !important/, "columns are clamped to 3..8");
});

test("YouTube Music: the volume slider value is squared, and reads back as the slider value", () => {
  const p = page("https://music.youtube.com/");
  const v = new p.ctx.HTMLMediaElement();
  v.volume = 0.5;
  assert.strictEqual(v._v, 0.25, "half the slider is a quarter of the power");
  assert.strictEqual(v.volume, 0.5, "YouTube Music still sees its own slider value");
  assert.throws(() => { v.volume = 2; }, /IndexSizeError/, "bad values still fail the normal way");
  p.ctx.__wlYT({ music_volume_curve: false });
  v.volume = 0.5;
  assert.strictEqual(v._v, 0.5, "turned off: linear again");
});

test("the volume curve is only applied on YouTube Music", () => {
  const p = page("https://www.youtube.com/");
  const v = new p.ctx.HTMLMediaElement();
  v.volume = 0.5;
  assert.strictEqual(v._v, 0.5);
});
