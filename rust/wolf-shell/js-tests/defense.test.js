// Runs the REAL assets/defense.js in a sandbox with a fake page and a fake local
// server. Run with:  node --test rust/wolf-shell/js-tests
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(process.env.DEFENSE_JS || path.join(__dirname, "..", "assets", "defense.js"), "utf8");
const tick = () => new Promise((r) => setImmediate(() => setImmediate(r)));

function page({ href, answer = () => null, muted = false }) {
  const timers = [], requests = [];
  const video = { currentTime: 12, muted };
  const u = new URL(href);
  const doc = {
    readyState: "complete", title: "A video", head: { appendChild() {} }, documentElement: {},
    getElementById: () => null, createElement: () => ({}),
    querySelector: (q) => (/video/.test(q) ? video : null),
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
