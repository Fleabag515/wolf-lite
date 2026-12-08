// Runs the REAL assets/youtube.js in a sandbox with a fake document. Run with:
//   node --test rust/wolf-shell/js-tests/youtube.test.js
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(path.join(__dirname, "..", "assets", "youtube.js"), "utf8");
const tick = () => new Promise((r) => setImmediate(() => setImmediate(r)));

function page(href, saved, gridWidth, extra) {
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
  const calls = [], listeners = {}, timers = [];
  const ctx = {
    document, location: { hostname: u.hostname, pathname: u.pathname }, HTMLMediaElement, MutationObserver: function () {},
    addEventListener(type, fn) { (listeners[type] = listeners[type] || []).push(fn); }, getComputedStyle: () => ({ paddingLeft: "0px", paddingRight: "0px" }), Promise, Object, Math, Number, URL, setTimeout: () => 0, setInterval: (fn) => timers.push(fn),
    __wlApi: (p) => { calls.push(p); return Promise.resolve(saved || null); },
    JSON: { parse: JSON.parse, stringify: JSON.stringify }, // the page's own, so its hooks stay in the page
    ...extra,
  };
  ctx.window = ctx;
  vm.createContext(ctx);
  vm.runInContext(src, ctx);
  const styleText = (id) => (appended.find((e) => e.tag === "style" && e.id === id) || {}).textContent || "";
  const fire = (type, e) => (listeners[type] || []).forEach((fn) => fn(e));
  const tickTimers = () => timers.forEach((fn) => fn());
  return { ctx, attrs, calls, fire, tickTimers, css: () => styleText("wl-youtube"), gridCss: () => styleText("wl-youtube-grid") };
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

test("ads: video ad data is removed before the player sees it, ad slots are hidden, and the switch turns both off", async () => {
  class PageResponse extends Response {} // the page's own, like its JSON
  const p = page("https://www.youtube.com/watch?v=x", null, undefined, { Response: PageResponse });
  assert.match(p.css(), /ytd-ad-slot-renderer/, "sponsored cards hidden by default");
  assert.match(p.css(), /ytd-rich-item-renderer:has\(ytd-ad-slot-renderer\)/, "and their slot in the grid, so no gap is left");
  // the page's own first player response: the ad schedule and its ads go; the ad
  // fields YouTube checks for stay, as uBlock Origin leaves them
  p.ctx.ytInitialPlayerResponse = { adPlacements: [1], playerAds: [1], adSlots: [1], adBreakHeartbeatParams: "x", videoDetails: { id: "x" } };
  assert.deepStrictEqual(Object.keys(p.ctx.ytInitialPlayerResponse), ["adSlots", "adBreakHeartbeatParams", "videoDetails"]);
  // moving to another video: a /player reply read with .json() ...
  const player = JSON.stringify({ adPlacements: [1], playerAds: [1], videoDetails: { id: "y" } });
  assert.deepStrictEqual(await new PageResponse(player).json(), { playerAds: [1], videoDetails: { id: "y" } });
  // ... or a streamed /get_watch reply, [{playerResponse}, {watchNextResponse}], parsed by the page
  const combined = JSON.stringify([{ playerResponse: { adPlacements: [1], adSlots: [1], videoDetails: {} } }, { watchNextResponse: { contents: {} } }]);
  assert.deepStrictEqual(p.ctx.JSON.parse(combined), [{ playerResponse: { adSlots: [1], videoDetails: {} } }, { watchNextResponse: { contents: {} } }], "the schedule gone, the related list kept");
  assert.deepStrictEqual(p.ctx.JSON.parse('{"a":[1,{"b":2}]}'), { a: [1, { b: 2 }] }, "other JSON is untouched");
  assert.strictEqual(p.ctx.JSON.parse('"x"'), "x");
  // turned off: everything as YouTube sent it
  p.ctx.__wlYT({ block_ads: false });
  assert.doesNotMatch(p.css(), /ytd-ad-slot-renderer/);
  assert.ok(p.ctx.JSON.parse(combined)[0].playerResponse.adPlacements);
  assert.ok((await new PageResponse(player).json()).adPlacements);
});

test("ads: YouTube Music, which doesn't check, loses every ad field", () => {
  const p = page("https://music.youtube.com/watch?v=x");
  p.ctx.ytInitialPlayerResponse = { adPlacements: [1], playerAds: [1], adSlots: [1], adBreakHeartbeatParams: "x", videoDetails: {} };
  assert.deepStrictEqual(Object.keys(p.ctx.ytInitialPlayerResponse), ["videoDetails"]);
  assert.strictEqual(p.ctx.google_ad_status, undefined, "ad_status is only stood in for on www.youtube.com");
});

test("ad-blocker message: not sent on, and if YouTube shows it anyway it's closed and the video plays on", () => {
  const p = page("https://www.youtube.com/watch?v=x");
  assert.strictEqual(p.ctx.google_ad_status, 1, "what YouTube's blocked ad_status.js would have set");
  assert.match(p.css(), /tp-yt-paper-dialog:has\(ytd-enforcement-message-view-model\)/, "hidden before it can show");
  // the message can come with the video's data
  const data = p.ctx.JSON.parse(JSON.stringify({ playerResponse: { auxiliaryUi: { messageRenderers: { enforcementMessageViewModel: { x: 1 }, other: 1 } } } }));
  assert.deepStrictEqual(data.playerResponse.auxiliaryUi.messageRenderers, { other: 1 });

  // ... or be shown later: YouTube opens the dialog and pauses the video
  let closed = 0, removed = 0, played = 0;
  const dialog = { close: () => closed++ };
  let nag = { closest: (q) => (q === "tp-yt-paper-dialog" ? dialog : null), remove: () => { removed++; nag = null; } };
  const video = { paused: false, play: () => { played++; video.paused = false; return Promise.resolve(); } };
  const player = { classList: { contains: () => false }, querySelector: (q) => (q === "video" ? video : null) };
  p.ctx.document.getElementById = (id) => (id === "movie_player" ? player : null);
  p.ctx.document.querySelector = (q) => (q === "ytd-enforcement-message-view-model" ? nag : null);
  p.fire("timeupdate", { target: video }); // playing
  video.paused = true;                      // paused by YouTube for the message
  p.tickTimers();
  assert.deepStrictEqual([closed, removed, played], [1, 1, 1], "closed like its X, and the video resumed");
  p.tickTimers();
  assert.deepStrictEqual([closed, played], [1, 1], "only once");

  // a video you paused long before the message stays paused
  nag = { closest: () => dialog, remove: () => { nag = null; } };
  video.paused = true;
  const now = Date.now;
  p.ctx.Date = { now: () => now() + 60000 };
  p.tickTimers();
  assert.deepStrictEqual([closed, played], [2, 1]);

  // with ad removal off, YouTube's message is left alone
  p.ctx.Date = Date;
  p.ctx.__wlYT({ block_ads: false });
  nag = { closest: () => dialog, remove: () => { nag = null; } };
  p.tickTimers();
  assert.strictEqual(closed, 2);
  assert.doesNotMatch(p.css(), /enforcement/);
});

test("ads: one that plays anyway is jumped to its end and skipped", () => {
  const p = page("https://www.youtube.com/watch?v=x");
  let skipped = 0;
  const video = { duration: 15, currentTime: 2 };
  const classes = new Set(["html5-video-player", "ad-showing"]);
  const player = { classList: { contains: (c) => classes.has(c) },
    querySelector: (q) => (q === "video" ? video : /skip/.test(q) ? { click: () => skipped++ } : null) };
  p.ctx.document.getElementById = (id) => (id === "movie_player" ? player : null);
  p.fire("timeupdate", {});
  assert.strictEqual(video.currentTime, 15, "jumped to the end of the ad");
  assert.strictEqual(skipped, 1, "and pressed Skip");
  classes.delete("ad-showing"); video.currentTime = 2;
  p.fire("timeupdate", {});
  assert.strictEqual(video.currentTime, 2, "the real video is never touched");
  // an ad that stalls before playing fires no media events, but its Skip button is pressed anyway
  classes.add("ad-showing"); video.duration = NaN; video.currentTime = 0;
  p.tickTimers();
  assert.strictEqual(skipped, 2, "stalled ad skipped by the timer");
  assert.strictEqual(video.currentTime, 0, "no seeking while the ad has no length yet");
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

test("the miniplayer button's icon is drawn like the fullscreen button next to it", () => {
  // YouTube's newer player pads a 24 px icon inside each button; the older one fills the button.
  for (const [viewBox, size] of [["0 0 24 24", "24"], ["0 0 36 36", "100%"]]) {
    const svg = () => { const a = {}; return { a, setAttribute: (n, v) => { a[n] = v; }, getAttribute: (n) => a[n] ?? null, append() {} }; };
    const ref = svg();
    ref.setAttribute("viewBox", viewBox);
    ref.setAttribute("width", size);
    const added = [], docListeners = {};
    const fsButton = { parentElement: { querySelector: () => null }, querySelector: (q) => (q === "svg" ? ref : null), before: (b) => added.push(b) };
    const movie = { querySelector: (q) => (q === ".ytp-fullscreen-button" ? fsButton : null) };
    const attrs = new Set(["data-ytx-controls"]);
    const document = {
      documentElement: { toggleAttribute() {}, hasAttribute: (n) => attrs.has(n), setAttribute() {}, removeAttribute() {}, appendChild() {}, append() {} },
      addEventListener: (t, fn) => (docListeners[t] = docListeners[t] || []).push(fn),
      querySelector: () => null, querySelectorAll: () => [], getElementById: (id) => (id === "movie_player" ? movie : null),
      createElement: (tag) => ({ tag, style: {}, append(c) { this.icon = c; }, addEventListener() {} }),
      createElementNS: (ns, tag) => (tag === "svg" ? svg() : { setAttribute() {} }),
    };
    page("https://www.youtube.com/watch?v=abc", null, 0, { document });
    docListeners["yt-navigate-finish"].forEach((fn) => fn());
    assert.strictEqual(added.length, 1, "one miniplayer button, before fullscreen");
    const icon = added[0].icon.a;
    assert.strictEqual(icon.viewBox, viewBox);
    assert.strictEqual(icon.width, size);
    assert.strictEqual(icon.height, size);
  }
});

test("the volume curve is only applied on YouTube Music", () => {
  const p = page("https://www.youtube.com/");
  const v = new p.ctx.HTMLMediaElement();
  v.volume = 0.5;
  assert.strictEqual(v._v, 0.5);
});
