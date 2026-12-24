// Runs the REAL assets/defense.js in a sandbox with a fake page and a fake local
// server. Run with:  node --test rust/wolf-shell/js-tests
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(process.env.DEFENSE_JS || path.join(__dirname, "..", "assets", "defense.js"), "utf8");
const tick = () => new Promise((r) => setImmediate(() => setImmediate(r)));

function page({ href, answer = () => null, muted = false, player = null, mini = false, frame = false }) {
  const timers = [], requests = [];
  const video = { currentTime: 12, duration: 600, muted };
  const u = new URL(href);
  const doc = {
    readyState: "complete", title: "A video", head: { appendChild() {} }, documentElement: {},
    getElementById: (id) => (id === "movie_player" ? player : null), createElement: () => ({}),
    querySelector: (q) => (/miniplayer-is-active/.test(q) ? (mini ? {} : null) : /video/.test(q) ? video : null),
    querySelectorAll: () => ({ forEach() {} }), addEventListener() {},
  };
  const ctx = {
    document: doc, URL, encodeURIComponent, Promise, JSON, console, Error, RegExp,
    location: { href, origin: u.origin, hostname: u.hostname, search: u.search, pathname: u.pathname },
    XMLHttpRequest: function () {},
    setInterval: (f, ms) => timers.push({ f, ms }),
    setTimeout: () => 0,
    fetch: (url) => { requests.push(String(url)); return Promise.resolve({ json: () => Promise.resolve(answer(String(url))) }); },
    WL_PORT: 8090, WL_TAB_ID: 3, WL_TOKEN: "secret+token/1",
  };
  ctx.XMLHttpRequest.prototype = { open() {}, send() {} };
  ctx.window = ctx;
  ctx.top = frame ? {} : ctx;
  vm.createContext(ctx);
  vm.runInContext(src, ctx);
  const sbTimer = timers.find((t) => t.ms === 300);
  return { ctx, video, requests, timers, sbPoll: async () => { sbTimer.f(); await tick(); } };
}

const YT = "https://www.youtube.com/watch?v=abcdefghijk";

test("a viewer's own mute is never undone by SponsorBlock", async () => {
  const p = page({ href: YT, muted: true, answer: () => ({ action: "none", reason: "not cached" }) });
  for (let i = 0; i < 5; i++) await p.sbPoll();   // five polls, 1.5 s of playback
  assert.strictEqual(p.video.muted, true, "the viewer muted this video; we must leave it muted");
});

test("a mute SponsorBlock applied is released when the segment ends", async () => {
  let action = "mute";
  const p = page({ href: YT, muted: false, answer: () => ({ action }) });
  await p.sbPoll();
  assert.strictEqual(p.video.muted, true, "muted for the sponsor segment");
  action = "none";
  await p.sbPoll();
  assert.strictEqual(p.video.muted, false, "released afterwards");
});

test("if the viewer had already muted, we do not take ownership and unmute later", async () => {
  let action = "mute";
  const p = page({ href: YT, muted: true, answer: () => ({ action }) });
  await p.sbPoll();
  action = "none";
  await p.sbPoll();
  assert.strictEqual(p.video.muted, true);
});

test("requests carry this tab's id and secret, properly encoded", async () => {
  const p = page({ href: YT, answer: () => ({ action: "none" }) });
  await p.sbPoll();
  const req = p.requests.find((r) => r.includes("/api/sb/decision"));
  assert.ok(req, "asked for a decision");
  assert.match(req, /tab_id=3/);
  assert.match(req, /tok=secret%2Btoken%2F1/);
});

test("the pop-out player is covered too, and reports what is playing for the start page", async () => {
  const popVideo = { currentTime: 95, duration: 1200, muted: false };
  const player = { getVideoData: () => ({ video_id: "popoutVid01", title: "Wolves & winter", author: "Nature" }), querySelector: () => popVideo };
  const p = page({ href: "https://www.youtube.com/", player, mini: true, answer: () => ({ action: "skip", jump_to: 130 }) });
  await p.sbPoll();
  const req = p.requests.find((r) => r.includes("/api/sb/decision"));
  assert.ok(req, "asked for a decision on the home page while the pop-out player plays");
  assert.match(req, /video=popoutVid01&t=95&/);
  assert.match(req, /&d=1200&title=Wolves%20%26%20winter&ch=Nature/);
  assert.strictEqual(popVideo.currentTime, 130.05, "the skip applies to the pop-out player's video");
});

test("the tab is told right away which video the small player shows, and when it is closed", async () => {
  const state = { mini: true }, player = { getVideoData: () => ({ video_id: "smallplayer", title: "T", author: "A" }) };
  const p = page({ href: "https://www.youtube.com/", player });
  p.ctx.document.querySelector = (q) => (/miniplayer-is-active/.test(q) ? (state.mini ? {} : null) : p.video);
  const told = () => p.requests.filter((r) => r.includes("/api/report-title")).map((r) => new URL(r).searchParams.get("playing"));
  assert.deepStrictEqual(told(), [""]);
  await p.sbPoll();
  await p.sbPoll();
  assert.deepStrictEqual(told(), ["", "smallplayer"], "once, not with every poll");
  state.mini = false;
  await p.sbPoll();
  assert.deepStrictEqual(told(), ["", "smallplayer", ""]);
  // On a watch page the address says it all; and other sites have nothing to say about it.
  const watch = page({ href: YT, player: { getVideoData: () => ({ video_id: "abcdefghijk" }) }, mini: true });
  await watch.sbPoll();
  assert.ok(watch.requests.filter((r) => r.includes("report-title")).every((r) => r.endsWith("&playing=")));
  assert.ok(page({ href: "https://example.com/" }).requests.every((r) => !r.includes("playing")));
});

test("a paused video still gets SponsorBlock answers but doesn't count as watching", async () => {
  const popVideo = { currentTime: 95, duration: 1200, muted: false, paused: true };
  const player = { getVideoData: () => ({ video_id: "popoutVid01", title: "Paused", author: "X" }), querySelector: () => popVideo };
  const p = page({ href: "https://www.youtube.com/watch?v=popoutVid01", player, answer: () => ({ action: "none" }) });
  await p.sbPoll();
  const req = p.requests.find((r) => r.includes("/api/sb/decision"));
  assert.ok(req && !/title=/.test(req), req);
});

test("a leftover player on a normal page is not mistaken for something playing", async () => {
  const player = { getVideoData: () => ({ video_id: "oldVideo001", title: "Old", author: "X" }), querySelector: () => ({ currentTime: 3 }) };
  const p = page({ href: "https://www.youtube.com/", player, mini: false, answer: () => ({ action: "none" }) });
  await p.sbPoll();
  assert.ok(p.requests.every((r) => !r.includes("/api/sb/decision")), p.requests.join("\n"));
});

test("it never polls a navigation queue any more", async () => {
  const p = page({ href: YT, answer: () => ({ action: "none" }) });
  await p.sbPoll();
  for (const t of p.timers) t.f();
  await tick();
  assert.ok(p.requests.every((r) => !r.includes("next-nav")), p.requests.join("\n"));
});

test("title reports include the secret and other sites never ask SponsorBlock", async () => {
  const p = page({ href: "https://example.com/watch?v=abcdefghijk", answer: () => ({}) });
  for (const t of p.timers) t.f();
  await tick();
  assert.ok(p.requests.some((r) => r.includes("/api/report-title") && r.includes("tok=secret%2Btoken%2F1") && r.includes("tab_id=3")), p.requests.join("\n"));
  assert.ok(p.requests.every((r) => !r.includes("/api/sb/decision")), "only YouTube pages query SponsorBlock");
});

test("a frame inside the page never reports its title as the tab's", async () => {
  const p = page({ href: "https://accounts.youtube.com/RotateCookiesPage", frame: true, answer: () => ({}) });
  for (const t of p.timers) t.f();
  await tick();
  assert.ok(p.requests.every((r) => !r.includes("/api/report-title")), p.requests.join("\n"));
});

test("blocking handles URL objects, trailing-dot hosts, and spares first-party and shell calls", async () => {
  const rules = { patterns: [{ t: "h", v: "tracker.test" }, { t: "s", v: "/ads/" }], selectors: [] };
  const p = page({ href: "https://site.test/", answer: (u) => (u.includes("/api/page-defense") ? rules : null) });
  await tick();
  const blocked = async (x) => { try { await p.ctx.fetch(x); return false; } catch (e) { return /wl-blocked/.test(String(e.message)); } };
  assert.ok(await blocked("https://tracker.test/p.js"), "plain host rule");
  assert.ok(await blocked(new URL("https://tracker.test/p.js")), "URL object");
  assert.ok(await blocked("https://TRACKER.test./p.js"), "trailing dot and case");
  assert.ok(await blocked("https://cdn.other.test/ads/x.js"), "substring rule on a third party");
  assert.ok(!(await blocked("https://site.test/ads/own-page")), "first-party paths are never substring-blocked");
  assert.ok(!(await blocked("https://news.test/ok")), "unrelated host");
});
