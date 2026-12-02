// Runs the REAL assets/youtube.js in a sandbox with a fake document. Run with:
//   node --test rust/wolf-shell/js-tests/youtube.test.js
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(path.join(__dirname, "..", "assets", "youtube.js"), "utf8");
const tick = () => new Promise((r) => setImmediate(() => setImmediate(r)));

function page(href, saved, gridWidth) {
  const attrs = new Set(), appended = [];
  // a YouTube video grid gridWidth CSS px wide (none if not given)
  const grid = { clientWidth: gridWidth };
  const root = {
    toggleAttribute: (n, on) => (on ? attrs.add(n) : attrs.delete(n)),
    hasAttribute: (n) => attrs.has(n),
    setAttribute: (n) => attrs.add(n), removeAttribute: (n) => attrs.delete(n),
    appendChild: (e) => { e.isConnected = true; appended.push(e); }, append: (e) => appended.push(e),
  };
  const document = {
    documentElement: root, addEventListener() {}, querySelector: () => null, getElementById: () => null,
    querySelectorAll: (q) => (q === "ytd-rich-grid-renderer" && gridWidth ? [grid] : []),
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
  const calls = [], listeners = {};
  const ctx = {
    document, location: { hostname: u.hostname, pathname: u.pathname }, HTMLMediaElement, MutationObserver: function () {},
    addEventListener(type, fn) { (listeners[type] = listeners[type] || []).push(fn); }, getComputedStyle: () => ({ paddingLeft: "0px", paddingRight: "0px" }), Promise, Object, Math, Number, JSON, URL, setTimeout: () => 0,
    __wlApi: (p) => { calls.push(p); return Promise.resolve(saved || null); },
  };
  ctx.window = ctx;
  vm.createContext(ctx);
  vm.runInContext(src, ctx);
  const styleText = (id) => (appended.find((e) => e.tag === "style" && e.id === id) || {}).textContent || "";
  const fire = (type, e) => (listeners[type] || []).forEach((fn) => fn(e));
  return { ctx, attrs, calls, fire, css: () => styleText("wl-youtube"), gridCss: () => styleText("wl-youtube-grid") };
}

test("does nothing outside YouTube", () => {
  const p = page("https://example.com/");
  assert.strictEqual(p.ctx.__wlYT, undefined);
  assert.strictEqual(p.calls.length, 0);
});

test("fixed layout: clutter hidden from the first paint, then saved settings apply", async () => {
  const p = page("https://www.youtube.com/", { layout: true, hide_shorts: false, click: "popout" });
  assert.match(p.css(), /ytd-reel-shelf-renderer/);
  assert.match(p.css(), /ytd-rich-grid-row, ytd-rich-grid-row > #contents \{ display: contents/);
  assert.deepStrictEqual(p.calls, ["/api/youtube"]);
  await tick();
  assert.doesNotMatch(p.css(), /ytd-reel-shelf-renderer/, "Shorts shown when the user turned hiding off");
  assert.ok(p.attrs.has("data-ytx-mini"), "pop-out mode reaches the click handler");
});

test("auto-fit: videos per row follow the grid width and the thumbnail size", () => {
  // 1632 px of grid: 320 px thumbnails + 16 px gaps -> 4 per row; 200 px -> 7; 120 px -> 12
  const p = page("https://www.youtube.com/", null, 1632);
  assert.match(p.gridCss(), /--ytd-rich-grid-items-per-row: 4 !important/);
  assert.match(p.gridCss(), /#contents \{ box-sizing: border-box !important; width: 1344px/, "rows are exactly 4 videos wide, centered");
  assert.match(p.gridCss(), /ytd-rich-item-renderer:not\(\[is-slim-media\]\):not\(\[is-post\]\) \{ max-width: 320px/, "each video is the chosen size");
  assert.doesNotMatch(p.gridCss(), /zoom/, "normal-size cards keep YouTube's own text size");
  p.ctx.__wlYT({ thumb_width: 200 });
  assert.match(p.gridCss(), /items-per-row: 7 !important/);
  assert.match(p.gridCss(), /max-width: 200px/);
  assert.match(p.gridCss(), /ytd-rich-item-renderer:not\(\[is-slim-media\]\):not\(\[is-post\]\) > \* \{ zoom: 0\.833 !important/, "small cards shrink their text with them");
  p.ctx.__wlYT({ thumb_width: 120 });
  assert.match(p.gridCss(), /items-per-row: 12 !important/);
  assert.match(p.gridCss(), /zoom: 0\.650 !important/, "but never below 65%, so titles stay readable");
  p.ctx.__wlYT({ thumb_width: 480 });
  assert.match(p.gridCss(), /items-per-row: 3 !important/);
  assert.match(p.gridCss(), /width: 1488px/);
  const per = p.ctx.__wlYTPerRow;
  assert.strictEqual(per(3200, 320), 9, "a wide screen fits more");
  assert.strictEqual(per(700, 480), 1, "never fewer than one");
  assert.strictEqual(per(2000, 9999), per(2000, 480), "sizes are clamped to 120..480");
  assert.strictEqual(per(2000, 1), per(2000, 120));
});

test("sound on hover previews: only for the preview under the mouse, never an autoplaying ad", () => {
  const p = page("https://www.youtube.com/");
  assert.ok(p.attrs.has("data-ytx-unmute"), "on by default");
  let unmutes = 0;
  const preview = { unMute: () => unmutes++, getBoundingClientRect: () => ({ left: 100, top: 100, right: 300, bottom: 212 }) };
  const play = () => { const video = { muted: true, closest: (q) => (q === "#inline-preview-player" ? preview : null) }; p.fire("playing", { target: video }); return video; };
  assert.strictEqual(play().muted, true, "an in-feed ad starts playing before the mouse has moved: stays muted");
  p.fire("pointermove", { clientX: 900, clientY: 600 });
  assert.strictEqual(play().muted, true, "mouse elsewhere on the page: stays muted");
  assert.strictEqual(unmutes, 0);
  p.fire("pointermove", { clientX: 150, clientY: 150 });
  assert.strictEqual(play().muted, false, "mouse over the preview: sound on");
  assert.strictEqual(unmutes, 1);
});

test("live updates: turning the layout off removes the grid and hiding; open-video mode clears pop-out", () => {
  const p = page("https://www.youtube.com/", null, 1632);
  p.ctx.__wlYT({ layout: false, click: "video" });
  assert.strictEqual(p.gridCss(), "");
  assert.doesNotMatch(p.css(), /display: contents/);
  assert.doesNotMatch(p.css(), /ytd-reel-shelf-renderer/);
  assert.ok(!p.attrs.has("data-ytx-mini"));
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
