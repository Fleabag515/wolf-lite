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
    document, location: { hostname: u.hostname, pathname: u.pathname, href: u.href, origin: u.origin, search: u.search }, HTMLMediaElement, MutationObserver: function () {},
    addEventListener(type, fn) { (listeners[type] = listeners[type] || []).push(fn); }, getComputedStyle: () => ({ paddingLeft: "0px", paddingRight: "0px" }), Promise, Object, Math, Number, URL, setTimeout: () => 0,
    setInterval: (fn) => timers.push(fn), clearInterval: (id) => { timers[id - 1] = () => {}; },
    __wlApi: (p) => { calls.push(p); return Promise.resolve(saved || null); },
    JSON: { parse: JSON.parse, stringify: JSON.stringify }, // the page's own, so its hooks stay in the page
    Response, TransformStream, TextDecoderStream, TextEncoderStream, atob, btoa,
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

// A page whose fetch answers from `replies` (address -> text or { text, type, pieces }), in pieces like a network stream.
// A reply knows where it came from, whatever the request said: `from` is that address.
class NetResponse extends Response { get url() { return this.from || ""; } }
function network(href, replies, sent = []) {
  return (u) => {
    const url = String(u && u.url ? u.url : u), full = new URL(url, href), r = replies[url] ?? replies[full.pathname + full.search] ?? "{}";
    const text = typeof r === "string" ? r : r.text, bytes = new TextEncoder().encode(text), size = r.pieces || 7;
    const body = new ReadableStream({ start(c) { for (let i = 0; i < bytes.length; i += size) c.enqueue(bytes.slice(i, i + size)); c.close(); } });
    const res = new NetResponse(body, { headers: { "content-type": r.type || "application/json" } });
    res.from = r.from || full.href;
    sent.push(res);
    return Promise.resolve(res);
  };
}
function fetching(href, replies, extra) {
  const sent = [];
  const p = page(href, null, undefined, { fetch: network(href, replies, sent), Response: NetResponse, ...extra });
  return Object.assign(p, { sent, last: () => sent[sent.length - 1] });
}
const WEB = { client: { clientName: "WEB", clientVersion: "2" } };
const PLAYS = { contentPlaybackContext: { vis: 0 } }; // what marks a request as the player's own
const AD_DATA = { responseContext: {}, playabilityStatus: { status: "OK" }, adPlacements: [{ x: "é" }], adSlots: [2], playerAds: [3], adBreakHeartbeatParams: "h", videoDetails: { videoId: "abc", title: "Ünïcode ✓" } };
// A player as YouTube's page has it, showing `id`; the list returned collects what it is told to load.
function player(p, id) {
  const loads = [];
  Object.defineProperty(loads, "showing", { value: id, writable: true }); // which video the player has; change it at will
  const el = { getPlayerResponse: () => ({ videoDetails: { videoId: loads.showing } }), getCurrentTime: () => 0, loadVideoById: (...a) => loads.push(a),
    classList: { contains: () => false }, querySelector: () => null };
  p.ctx.document.getElementById = (x) => (x === "movie_player" ? el : null);
  return loads;
}

test("ads: a watch page asks for a video's data without ads; other requests, and YouTube's own objects, are left alone", () => {
  const p = page("https://www.youtube.com/watch?v=abc"), str = p.ctx.JSON.stringify;
  // moving to another video: one request for the player's data and the related list
  const combined = { context: WEB, playerRequest: { videoId: "abc", playbackContext: PLAYS }, watchNextRequest: { videoId: "abc" } };
  assert.strictEqual(JSON.parse(str(combined)).playerRequest.params, "eAFgAQ", "the flag is the request's params");
  assert.deepStrictEqual(JSON.parse(str(combined)).watchNextRequest, { videoId: "abc" });
  assert.strictEqual(combined.playerRequest.params, undefined, "YouTube's own object is not changed");
  // the player asking by itself, with params of its own (a video opened from search): the flag is added to them
  const own = { context: WEB, videoId: "abc", playbackContext: PLAYS, params: "ugUEEgJlbg%3D%3D" };
  const merged = Buffer.from(JSON.parse(str(own)).params, "base64url");
  assert.deepStrictEqual(merged, Buffer.concat([Buffer.from("ugUEEgJlbg==", "base64"), Buffer.from("eAFgAQ", "base64url")]), "both sets of protobuf fields, theirs first");
  assert.strictEqual(own.params, "ugUEEgJlbg%3D%3D");
  // not for these
  const same = (o, why) => assert.deepStrictEqual(JSON.parse(str(o)), o, why);
  same({ context: WEB, videoId: "abc", playbackContext: PLAYS, params: "YAHIAQE%3D" }, "a hover preview already has no ads");
  same({ context: { client: { clientName: "WEB_EMBEDDED_PLAYER" } }, videoId: "abc", playbackContext: PLAYS }, "an embedded player");
  same({ context: WEB, playerRequest: { videoId: "abc", playbackContext: PLAYS }, params: "x" }, "Shorts");
  same({ context: WEB, videoId: "abc", racyCheckOk: false, captionsRequested: false }, "the related list's own request");
  same({ context: WEB, videoId: "abc", playbackContext: { vis: 0, lactMilliseconds: "-1" }, params: "x" }, "also when it says a little about playback");
  same({ context: WEB, browseId: "FEwhat_to_watch" }, "the home page");
  assert.strictEqual(str({ a: [1, "x"] }, null, 1), JSON.stringify({ a: [1, "x"] }, null, 1), "anything else, with every argument passed on");
  assert.strictEqual(str(undefined), undefined);
  // YouTube tests JSON.parse and Response.json with made-up ad data: they are not hooked at all
  assert.strictEqual(p.ctx.JSON.parse, JSON.parse);
  assert.ok(!Object.hasOwn(p.ctx.Response.prototype, "__wl") && p.ctx.Response === Response);
  assert.match(Function.prototype.toString.call(str), /\[native code\]/, "and the hook that is there reads as native code");
  // turned off, and on YouTube Music: requests as YouTube wrote them
  p.ctx.__wlYT({ block_ads: false });
  same(combined, "ad removal off");
  same({ context: { client: { clientName: "WEB" } }, videoId: "abc", playbackContext: PLAYS }, "ad removal off");
  const music = page("https://music.youtube.com/watch?v=abc");
  assert.deepStrictEqual(JSON.parse(music.ctx.JSON.stringify(own)), own);
});

test("ads: ad fields that come anyway are renamed as the reply streams past, in video data only", async () => {
  const data = JSON.stringify([{ playerResponse: AD_DATA }, { watchNextResponse: { contents: {} } }]);
  const made = JSON.stringify({ adPlacements: true, playerAds: true, playerResponse: { adPlacements: true, playerAds: true } });
  const decoy = "data:application/json;base64," + Buffer.from(made).toString("base64");
  const p = fetching("https://www.youtube.com/watch?v=abc", {
    // YouTube's test: the request says it is for video data, the reply comes from a data: address
    "https://www.youtube.com/youtubei/v1/player?key=k&prettyPrint=false": { text: made, from: decoy, pieces: 100000 },
    "/youtubei/v1/get_watch?prettyPrint=false": data,
    "/youtubei/v1/player?prettyPrint=false": { text: JSON.stringify(AD_DATA), pieces: 100000 },
    "/youtubei/v1/next?prettyPrint=false": JSON.stringify(AD_DATA),
    "https://example.com/youtubei/v1/player": JSON.stringify(AD_DATA),
    "/youtubei/v1/player?alt=proto": { text: JSON.stringify(AD_DATA), type: "application/x-protobuf" },
    [decoy]: made,
  });
  // a streamed get_watch reply, cut into 7-byte pieces: keys and letters split across pieces
  const res = await p.ctx.fetch("/youtubei/v1/get_watch?prettyPrint=false");
  assert.strictEqual(res.url, "https://www.youtube.com/youtubei/v1/get_watch?prettyPrint=false", "it still says where it came from");
  assert.strictEqual(res.status, 200);
  const text = await res.text(), got = JSON.parse(text)[0].playerResponse;
  assert.strictEqual(Buffer.byteLength(text), Buffer.byteLength(data), "same size as sent");
  assert.ok(!("adPlacements" in got) && !("adSlots" in got) && !("playerAds" in got), "the player finds no ads");
  assert.strictEqual(got.adBreakHeartbeatParams, "h", "this one stays on www.youtube.com");
  assert.deepStrictEqual(got.videoDetails, AD_DATA.videoDetails, "everything else arrives whole");
  assert.deepStrictEqual(JSON.parse(text)[1], { watchNextResponse: { contents: {} } });
  assert.strictEqual(Object.keys(got).length, Object.keys(AD_DATA).length, "the fields are still there, under names nobody reads");
  const one = JSON.parse(await (await p.ctx.fetch(new URL("https://www.youtube.com/youtubei/v1/player?prettyPrint=false"))).text());
  assert.ok(!("adPlacements" in one) && one.videoDetails.videoId === "abc", "a reply in one piece, asked for with a URL object");
  // left exactly as they are: the same object YouTube's fetch returned
  for (const u of ["/youtubei/v1/next?prettyPrint=false", "https://example.com/youtubei/v1/player", "/youtubei/v1/player?alt=proto", decoy]) {
    assert.strictEqual(await p.ctx.fetch(u), p.last(), u.slice(0, 40));
  }
  const trap = { url: "https://www.youtube.com/youtubei/v1/player?key=k&prettyPrint=false", method: "POST" };
  assert.strictEqual(await p.ctx.fetch(trap), p.last(), "the request claiming to be for video data is seen through");
  assert.deepStrictEqual(await (await p.ctx.fetch(trap)).json(), JSON.parse(made), "so YouTube's made-up test data comes back whole");
  assert.match(Function.prototype.toString.call(p.ctx.fetch), /\[native code\]/);
  // the "Ad blockers are not allowed" message can ride along with a video's data
  const nag = fetching("https://www.youtube.com/watch?v=abc", { "/youtubei/v1/player": JSON.stringify({ auxiliaryUi: { messageRenderers: { enforcementMessageViewModel: { x: 1 }, other: 1 } } }) });
  const aux = JSON.parse(await (await nag.ctx.fetch("/youtubei/v1/player")).text()).auxiliaryUi.messageRenderers;
  assert.ok(!aux.enforcementMessageViewModel && aux.other === 1);
  // YouTube Music loses every ad field; with ad removal off nothing is touched
  const music = fetching("https://music.youtube.com/watch?v=abc", { "/youtubei/v1/player": JSON.stringify(AD_DATA) });
  assert.ok(!("adBreakHeartbeatParams" in JSON.parse(await (await music.ctx.fetch("/youtubei/v1/player")).text())));
  p.ctx.__wlYT({ block_ads: false });
  assert.strictEqual(await p.ctx.fetch("/youtubei/v1/get_watch?prettyPrint=false"), p.last());
});

test("ads: the first page's data loses its ads, and the player loads the video again to ask without them", () => {
  const p = page("https://www.youtube.com/watch?v=abc");
  assert.match(p.css(), /ytd-ad-slot-renderer/, "sponsored cards hidden by default");
  assert.match(p.css(), /ytd-rich-item-renderer:has\(ytd-ad-slot-renderer\)/, "and their slot in the grid, so no gap is left");
  assert.doesNotMatch(p.css(), /#player-ads/, "but not the box YouTube checks is still showing");
  const loads = player(p, "abc");
  p.ctx.ytInitialPlayerResponse = { ...AD_DATA, auxiliaryUi: { messageRenderers: { enforcementMessageViewModel: {}, other: 1 } } };
  assert.deepStrictEqual(Object.keys(p.ctx.ytInitialPlayerResponse), ["responseContext", "playabilityStatus", "adBreakHeartbeatParams", "videoDetails", "auxiliaryUi"]);
  assert.deepStrictEqual(p.ctx.ytInitialPlayerResponse.auxiliaryUi.messageRenderers, { other: 1 });
  p.tickTimers();
  p.tickTimers();
  assert.deepStrictEqual(loads, [["abc"]], "loaded again, once");
  // a link to a moment in the video keeps its moment
  const q = page("https://www.youtube.com/watch?v=abc&t=90s"), again = player(q, "abc");
  q.ctx.ytInitialPlayerResponse = { ...AD_DATA, playerConfig: { playbackStartConfig: { startSeconds: 90 } } };
  q.tickTimers();
  assert.deepStrictEqual(again, [["abc", 90]]);
  // data that came without ads is used as it is
  const r = page("https://www.youtube.com/watch?v=abc"), none = player(r, "abc");
  r.ctx.ytInitialPlayerResponse = { videoDetails: { videoId: "abc" } };
  r.tickTimers();
  assert.deepStrictEqual(none, []);
  // turned off: everything as YouTube sent it
  const off = page("https://www.youtube.com/watch?v=abc"), never = player(off, "abc");
  off.ctx.__wlYT({ block_ads: false });
  off.ctx.ytInitialPlayerResponse = { ...AD_DATA };
  off.tickTimers();
  assert.ok(off.ctx.ytInitialPlayerResponse.adPlacements && never.length === 0);
  assert.doesNotMatch(off.css(), /ytd-ad-slot-renderer/);
  // YouTube Music: every ad field goes, and nothing is loaded twice
  const music = page("https://music.youtube.com/watch?v=abc"), m = player(music, "abc");
  music.ctx.ytInitialPlayerResponse = { ...AD_DATA };
  music.tickTimers();
  assert.deepStrictEqual(Object.keys(music.ctx.ytInitialPlayerResponse), ["responseContext", "playabilityStatus", "videoDetails"]);
  assert.strictEqual(m.length, 0);
  assert.strictEqual(music.ctx.google_ad_status, undefined, "ad_status is only stood in for on www.youtube.com");
});

test("ads: if YouTube refuses the flag, the next one is tried, then none; a video that can't be played anyway changes nothing", async () => {
  const reply = (status, id) => JSON.stringify({ responseContext: {}, playabilityStatus: { status }, videoDetails: { videoId: id } });
  const replies = {};
  const p = fetching("https://www.youtube.com/watch?v=abc", replies);
  const loads = player(p, "abc");
  // what a request for video `id` would carry, and what happens when YouTube answers it with `status`
  const flag = (id) => JSON.parse(p.ctx.JSON.stringify({ context: WEB, videoId: id, playbackContext: PLAYS })).params;
  const answer = async (status, id) => {
    loads.showing = id;
    replies["/youtubei/v1/player"] = reply(status, id);
    await (await p.ctx.fetch("/youtubei/v1/player")).text();
    p.tickTimers();
  };
  assert.strictEqual(flag("abc"), "eAFgAQ");
  await answer("OK", "abc");
  assert.strictEqual(loads.length, 0, "a video that plays is left alone");
  await answer("UNPLAYABLE", "zzz");
  assert.strictEqual(loads.length, 0, "so is a refusal for some other video, such as a hover preview");
  assert.strictEqual(flag("abc"), "eAFgAQ");
  // refused: the same video is loaded again, asking with the second flag
  await answer("UNPLAYABLE", "abc");
  assert.deepStrictEqual(loads, [["abc"]]);
  assert.strictEqual(flag("abc"), "oAEBogYBLg");
  await answer("OK", "abc");
  assert.strictEqual(flag("def"), "oAEBogYBLg", "it worked, so it is used from now on");
  // that one refused too, later: asked again with no flag, which works
  await answer("UNPLAYABLE", "def");
  assert.deepStrictEqual(loads[1], ["def"]);
  assert.strictEqual(flag("def"), undefined);
  await answer("OK", "def");
  assert.strictEqual(flag("ghi"), undefined, "no flag left: ads are still renamed away, videos just start late");

  // a video that can't be played whatever is asked: both flags and no flag are tried, then all is as before
  const q = fetching("https://www.youtube.com/watch?v=abc", replies), again = player(q, "abc");
  const qflag = (id) => JSON.parse(q.ctx.JSON.stringify({ context: WEB, videoId: id, playbackContext: PLAYS })).params;
  const qanswer = async (status, id) => { replies["/youtubei/v1/player"] = reply(status, id); await (await q.ctx.fetch("/youtubei/v1/player")).text(); q.tickTimers(); };
  qflag("abc");
  await qanswer("UNPLAYABLE", "abc");
  qflag("abc");
  await qanswer("UNPLAYABLE", "abc");
  qflag("abc");
  await qanswer("UNPLAYABLE", "abc");
  assert.strictEqual(again.length, 2);
  assert.strictEqual(qflag("abc"), "eAFgAQ", "back to the first flag");
  await qanswer("UNPLAYABLE", "abc");
  assert.strictEqual(again.length, 2, "and the same video isn't tried all over again");
  // a stream that hasn't started, or needs a sign-in, is not a refusal
  qflag("live");
  await qanswer("LIVE_STREAM_OFFLINE", "live");
  await qanswer("LOGIN_REQUIRED", "live");
  assert.strictEqual(again.length, 2);
});

test("ads: a video that comes with ads although it was asked for without is asked for again with the next flag, once", async () => {
  const replies = {}, p = fetching("https://www.youtube.com/watch?v=abc", replies), loads = player(p, "abc");
  const flag = (id) => JSON.parse(p.ctx.JSON.stringify({ context: WEB, videoId: id, playbackContext: PLAYS })).params;
  const answer = async (id, ads) => {
    loads.showing = id;
    replies["/youtubei/v1/player"] = JSON.stringify({ playabilityStatus: { status: "OK" }, videoDetails: { videoId: id }, x: "y".repeat(50), ...(ads ? { adPlacements: [1], adSlots: [2] } : {}) });
    const text = await (await p.ctx.fetch("/youtubei/v1/player")).text();
    assert.ok(!/adPlacements|adSlots/.test(text), "the page never sees them");
    p.tickTimers();
  };
  assert.strictEqual(flag("abc"), "eAFgAQ");
  await answer("abc", false);
  assert.strictEqual(loads.length, 0);
  await answer("other", true);
  assert.strictEqual(loads.length, 0, "some other video's data");
  await answer("abc", true);
  assert.deepStrictEqual(loads, [["abc"]]);
  assert.strictEqual(flag("abc"), "oAEBogYBLg");
  await answer("abc", true);
  assert.strictEqual(loads.length, 1, "with ads again: nothing better to try, so it isn't loaded over and over");
  assert.strictEqual(flag("def"), "oAEBogYBLg");
});

test("sound: a video you open isn't started muted by the data that comes without ads; a hover preview still is", async () => {
  const data = (id) => JSON.stringify({ playabilityStatus: { status: "OK" }, x: "y".repeat(40), videoDetails: { videoId: id }, playerConfig: { audioConfig: { loudnessDb: -3, muteOnStart: true, more: 1 } } });
  class XHR { open(method, url) { this.url = url; } get responseText() { return this.text; } get response() { return this.responseType === "json" ? this.json : this.text; } }
  const replies = {}, p = fetching("https://www.youtube.com/watch?v=abc", replies, { XMLHttpRequest: XHR });
  const ask = (id, more) => p.ctx.JSON.stringify({ context: WEB, videoId: id, playbackContext: PLAYS, ...more });
  const muted = async (id, pieces = 7, address = "/youtubei/v1/player") => {
    const both = /get_watch/.test(address);
    replies[address] = { text: both ? `[{"playerResponse":${data(id)}},{"watchNextResponse":{}}]` : data(id), pieces };
    const got = JSON.parse(await (await p.ctx.fetch(address)).text()), { loudnessDb, muteOnStart, more } = (both ? got[0].playerResponse : got).playerConfig.audioConfig;
    assert.deepStrictEqual([loudnessDb, more], [-3, 1], "the rest arrives whole");
    return !!muteOnStart;
  };
  ask("abc");
  for (const pieces of [1, 7, 100000]) assert.strictEqual(await muted("abc", pieces), false, "in pieces of " + pieces);
  assert.strictEqual(await muted("other"), true, "some other video's data, such as an ad between the videos");
  p.ctx.JSON.stringify({ context: WEB, playerRequest: { videoId: "def", playbackContext: PLAYS }, watchNextRequest: { videoId: "def" } });
  assert.strictEqual(await muted("def", 7, "/youtubei/v1/get_watch"), false, "moving to another video");
  assert.strictEqual(await muted("trailer", 7, "/youtubei/v1/get_watch"), false, "a paid one, answered with its trailer");
  // hovering over the video you just had open: its preview starts the way YouTube wants it to
  ask("def", { params: "YAHIAQE%3D" });
  assert.strictEqual(await muted("def"), true, "a hover preview of the same video");
  ask("def");
  assert.strictEqual(await muted("def"), false, "and opening it again");
  // the same through an XHR, read as text and as JSON
  const x = new p.ctx.XMLHttpRequest();
  x.open("POST", "/youtubei/v1/player");
  Object.assign(x, { readyState: 4, text: data("def"), json: JSON.parse(data("def")) });
  assert.ok(!JSON.parse(x.responseText).playerConfig.audioConfig.muteOnStart);
  x.responseType = "json";
  assert.ok(!x.response.playerConfig.audioConfig.muteOnStart && x.response.playerConfig.audioConfig.more === 1);
});

test("ads: an XHR for video data is cleaned too, and so is a blank frame YouTube makes to get a fresh fetch", async () => {
  // a small XMLHttpRequest: the text arrives in two halves
  class XHR {
    open(method, url) { this.url = url; this.readyState = 1; this._text = ""; }
    get responseText() { return this._text; }
    get response() { return this.responseType === "json" ? this._json : this._text; }
  }
  const p = page("https://www.youtube.com/watch?v=abc", null, undefined, { XMLHttpRequest: XHR });
  const text = JSON.stringify(AD_DATA), cut = text.indexOf("adSlots") + 3;
  const x = new p.ctx.XMLHttpRequest();
  x.open("POST", "/youtubei/v1/player?prettyPrint=false");
  x.readyState = 3; x._text = text.slice(0, cut);
  assert.strictEqual(x.responseText, rename(x.responseText), "nothing readable is an ad key");
  assert.strictEqual(x.responseText.length, text.lastIndexOf('"', cut), "a key cut in two waits for its other half");
  x.readyState = 4; x._text = text;
  const got = JSON.parse(x.responseText);
  assert.ok(!("adPlacements" in got) && !("adSlots" in got) && got.videoDetails.videoId === "abc");
  assert.strictEqual(x.response, x.responseText);
  const j = new p.ctx.XMLHttpRequest();
  j.open("POST", "/youtubei/v1/player"); j.responseType = "json"; j.readyState = 4; j._json = JSON.parse(text);
  assert.deepStrictEqual(Object.keys(j.response), ["responseContext", "playabilityStatus", "adBreakHeartbeatParams", "videoDetails"], "read as JSON: the fields are gone");
  const other = new p.ctx.XMLHttpRequest();
  other.open("GET", "/youtubei/v1/browse"); other.readyState = 4; other._text = text;
  assert.strictEqual(other.responseText, text, "other addresses untouched");
  function rename(t) { return t.replace(/"(adPlacements|adSlots|playerAds)"/g, "!"); }

  // a blank frame inside the page: LiteWolf's scripts run there too, and hand its window to the page's hook
  const replies = { "/youtubei/v1/player": JSON.stringify(AD_DATA) };
  const top = fetching("https://www.youtube.com/watch?v=abc", replies);
  const before = network("https://www.youtube.com/watch?v=abc", replies);
  const blank = { location: { hostname: "", href: "about:blank" }, parent: top.ctx, fetch: before, JSON: { parse: JSON.parse, stringify: JSON.stringify },
    Object, Response: NetResponse, TransformStream, TextDecoderStream, TextEncoderStream };
  blank.window = blank;
  vm.createContext(blank);
  vm.runInContext(src, blank);
  assert.notStrictEqual(blank.fetch, before, "its fetch is hooked");
  assert.ok(!("adPlacements" in JSON.parse(await (await blank.fetch("/youtubei/v1/player")).text())));
  assert.strictEqual(JSON.parse(blank.JSON.stringify({ context: WEB, videoId: "abc", playbackContext: PLAYS })).params, "eAFgAQ");
  assert.strictEqual(blank.__wlYT, undefined, "and nothing else of the YouTube script runs there");
  // a blank frame anywhere else is left alone
  const elsewhere = { location: { hostname: "", href: "about:blank" }, parent: page("https://example.com/").ctx, fetch: before, JSON: { stringify: JSON.stringify }, Object };
  elsewhere.window = elsewhere;
  vm.createContext(elsewhere);
  vm.runInContext(src, elsewhere);
  assert.strictEqual(elsewhere.fetch, before);
});

test("ad-blocker message: if YouTube shows it anyway it's closed and the video plays on", () => {
  const p = page("https://www.youtube.com/watch?v=x");
  assert.strictEqual(p.ctx.google_ad_status, 1, "what YouTube's blocked ad_status.js would have set");
  assert.match(p.css(), /tp-yt-paper-dialog:has\(ytd-enforcement-message-view-model\)/, "hidden before it can show");

  // YouTube opens the dialog and pauses the video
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
  const preview = { closest: () => null, unMute: () => unmutes++, getBoundingClientRect: () => ({ left: 100, top: 100, right: 300, bottom: 212 }) };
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

test("promotions that look like ads are hidden outside an ad's place too", () => {
  const css = page("https://www.youtube.com/").css();
  assert.match(css, /ytd-rich-item-renderer:has\(feed-ad-metadata-view-model, ad-button-view-model/);
});

test("Linux only: no blur under the top bar", () => {
  const linux = page("https://www.youtube.com/", null, 1300, { WL_IPC: true }), other = page("https://www.youtube.com/", null, 1300);
  assert.match(linux.css(), /#frosted-glass \{ backdrop-filter: none/);
  assert.ok(!/frosted/.test(other.css()));
  assert.ok(!/frosted/.test(page("https://music.youtube.com/", null, 0, { WL_IPC: true }).css()));
});

// The highlight behind a card reaches out of it, and while a preview lies over the card the card
// isn't ":hover": a rule that clips cards, even "all but the one under the mouse", cuts it off.
test("nothing clips a video's card or depends on the mouse being over it", () => {
  for (const more of [{ WL_IPC: true }, {}]) {
    const p = page("https://www.youtube.com/", null, 1300, more);
    for (const rule of (p.css() + p.gridCss()).split("}")) {
      const [cards, what] = rule.split("{");
      if (!/ytd-rich-item-renderer/.test(cards)) continue;
      assert.ok(!/:hover|:focus/.test(cards), cards);
      assert.ok(!/content-visibility|contain|overflow|clip|padding/.test(what), what);
    }
    assert.match(p.gridCss(), /max-width: 320px !important; margin-left: 8px !important; margin-right: 8px/);
  }
});

test("sound: a hover preview and the video you chose are never heard together", () => {
  const p = page("https://www.youtube.com/"), later = [];
  p.ctx.setTimeout = (fn) => later.push(fn);
  let state = -1, unmutes = 0, mutes = 0;
  const preview = { closest: () => null, unMute: () => unmutes++, mute: () => mutes++, getBoundingClientRect: () => ({ left: 0, top: 0, right: 300, bottom: 200 }) };
  p.ctx.document.getElementById = (id) => (id === "movie_player" ? { getPlayerState: () => state } : id === "inline-preview-player" ? preview : null);
  const starts = (where) => { const video = { muted: true, closest: (q) => (q === where ? preview : null) }; p.fire("playing", { target: video }); return video; };
  p.fire("pointermove", { clientX: 50, clientY: 50 });
  starts("#inline-preview-player");
  assert.strictEqual(unmutes, 1);
  state = 3; // the chosen video is loading: neither the second try nor a new preview gets sound
  later.forEach((fn) => fn());
  assert.strictEqual(starts("#inline-preview-player").muted, true);
  assert.strictEqual(unmutes, 1);
  state = 1;
  starts("#movie_player");
  assert.strictEqual(mutes, 1, "a preview still there goes quiet when the chosen video starts");
});

// A home page of 1920 x 1000 with YouTube's bars and one preview box lying over a card.
function previewPage(more) {
  const at = (left, top, width, height) => () => ({ left, top, width, height, right: left + width, bottom: top + height });
  const marks = new Map(), vars = {}, state = { plays: true, watch: null };
  const video = { paused: false, currentTime: 1, muted: true };
  const card = { kind: "card", closest: (q) => (q.startsWith("ytd-ad-slot") ? card.ad || null : card) };
  const box = {
    place: [920, 300, 320, 180],
    getBoundingClientRect: () => at(...box.place)(), getClientRects: () => (box.place[2] ? [1] : []), contains: (e) => e === preview || e === box,
    style: { setProperty: (k, v) => (vars[k] = parseFloat(v)) }, setAttribute: (k, v) => marks.set(k, v), removeAttribute: (k) => marks.delete(k),
    querySelector: (q) => (q === "#inline-preview-player" ? preview : q === ".ytdVideoPreviewPlaying" && state.plays ? {} : null), closest: () => box,
  };
  const preview = { closest: (q) => (/hit-box/.test(q) ? box : q === "#inline-preview-player" ? preview : null), getBoundingClientRect: () => at(...box.place)(), querySelector: () => video };
  const p = page("https://www.youtube.com/", null, 0, { innerHeight: 1000, MutationObserver: function (fn) { state.watch = fn; this.observe = this.disconnect = () => {}; }, ...more });
  p.ctx.document.documentElement.clientWidth = 1920;
  p.ctx.document.elementsFromPoint = () => [box, card];
  p.ctx.document.getElementById = (id) => ({ "page-manager": { getBoundingClientRect: at(240, 56, 1680, 5000) }, "masthead-container": { getBoundingClientRect: at(0, 0, 1920, 56) }, "frosted-glass": { getBoundingClientRect: at(0, 0, 1920, 112) } })[id] || null;
  const grown = () => marks.has("data-ytx-grown");
  // where the grown box is, by what the style sheet says: 1.25 times, from --ytx-x / --ytx-y
  const where = () => { const [l, t, w, h] = box.place, x = vars["--ytx-x"], y = vars["--ytx-y"]; return [l - x / 4, t - y / 4, w * 1.25, h * 1.25].map(Math.round); };
  const hover = (x, y) => p.fire("pointermove", { clientX: x, clientY: y });
  const starts = () => p.fire("playing", { target: { closest: (q) => (q === "#inline-preview-player" ? preview : null) } });
  const over = (e) => p.fire("pointerover", { target: { closest: (q) => (/hit-box/.test(q) ? e : null) } });
  return { ...p, box, card, video, state, grown, where, hover, starts, over };
}

test("hover previews grow once the video runs, and stay inside the page's part of the window", () => {
  for (const [place, want] of [
    [[920, 300, 320, 180], [880, 278, 400, 225]], // in the middle: the same on all sides
    [[248, 300, 320, 180], [240, 278, 400, 225]], // beside the sidebar
    [[1592, 300, 320, 180], [1520, 278, 400, 225]], // at the right edge
    [[920, 120, 320, 180], [880, 112, 400, 225]], // below the top bar
    [[920, 50, 320, 180], [880, 112, 400, 225]], // half under it
    [[920, 900, 320, 180], [880, 775, 400, 225]], // half below the window
  ]) {
    const p = previewPage();
    p.box.place = place;
    p.hover(place[0] + 100, Math.min(990, place[1] + 90));
    assert.ok(!p.grown(), "not before it plays");
    p.starts();
    assert.ok(p.grown());
    assert.deepStrictEqual(p.where(), want);
  }
});

test("hover previews don't grow without the mouse on them, for ads, for upright videos, or without room", () => {
  const no = (why, set) => { const p = previewPage(); p.hover(1000, 350); set(p); p.starts(); assert.ok(!p.grown(), why); };
  no("mouse elsewhere", (p) => p.hover(1500, 800));
  no("an ad's place", (p) => (p.card.ad = {}));
  no("upright, as Shorts are", (p) => { p.box.place = [920, 300, 180, 320]; });
  no("no room", (p) => { p.box.place = [300, 120, 1500, 840]; });
});

test("a grown preview is small again when the mouse leaves it and before it goes to the next card", () => {
  const p = previewPage();
  p.hover(1000, 350);
  p.starts();
  p.over(p.box);
  p.state.watch();
  assert.ok(p.grown(), "the mouse moves about in it");
  p.over(null);
  assert.ok(!p.grown(), "the mouse left");
  p.over(p.box);
  assert.ok(p.grown(), "and came back while it plays");
  p.state.plays = false;
  p.state.watch();
  assert.ok(!p.grown(), "YouTube ended the preview");
  p.video.paused = true;
  p.over(p.box);
  assert.ok(!p.grown(), "nothing plays");
});

test("the queue button in a hover preview chooses \"Add to queue\" in the card's menu, and nothing else happens", async () => {
  const make = (own, lang) => {
    const did = [], added = [], waits = [];
    const made = () => ({ style: {}, kids: [], setAttribute() {}, append(...k) { this.kids.push(...k); } });
    const p = page("https://www.youtube.com/", null, 0, { CSS: { escape: (s) => s }, KeyboardEvent: function () {}, setTimeout: (fn) => { waits.push(fn); return 0; } });
    const d = p.ctx.document, menu = { click: () => did.push("menu") };
    const item = { offsetParent: {}, textContent: " Add to queue ", querySelector: () => ({ click: () => did.push("queued") }) };
    const list = { querySelector: () => (own || added.length ? {} : null), append: (e) => added.push(e) };
    const preview = { closest: (q) => (q === "ytd-video-preview" ? { querySelector: () => list } : null), getVideoData: () => ({ video_id: "abc" }) };
    d.documentElement.lang = lang || "en";
    d.createElement = d.createElementNS = made;
    d.getElementById = (id) => (id === "inline-preview-player" ? preview : null);
    d.querySelector = (q) => (/v=abc/.test(q) ? { querySelector: () => menu } : null);
    d.querySelectorAll = (q) => (/ytd-popup-container/.test(q) ? [item] : []);
    p.fire("playing", { target: { closest: (q) => (q === "#inline-preview-player" ? preview : null) } });
    waits.splice(0).forEach((fn) => fn());
    return { p, did, added };
  };
  const { p, did, added } = make();
  assert.strictEqual(added.length, 1, "one button, however often it looks");
  const btn = added[0].kids[0].kids[0];
  assert.strictEqual(btn.title, "Add to queue");
  let stopped = 0;
  p.fire("click", { target: { closest: (q) => (q === ".ytx-queue-button" ? btn : null) }, preventDefault: () => stopped++, stopImmediatePropagation: () => stopped++ });
  await tick();
  assert.strictEqual(stopped, 2, "the click doesn't open the video");
  assert.deepStrictEqual(did, ["menu", "queued"]);
  assert.ok(!p.attrs.has("data-ytx-queueing"), "menus show again");
  assert.strictEqual(make(true).added.length, 0, "not beside YouTube's own");
  assert.strictEqual(make(false, "de").added.length, 0, "only where the menu's label is known");
});
