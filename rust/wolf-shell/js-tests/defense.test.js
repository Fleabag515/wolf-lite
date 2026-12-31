// Runs the REAL assets/defense.js in a sandbox with a fake page and a fake local
// server. Run with:  node --test rust/wolf-shell/js-tests
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(process.env.DEFENSE_JS || path.join(__dirname, "..", "assets", "defense.js"), "utf8");
const NOTHING_TO_ASK = { action: "none", next_skip_in: null };
const tick = () => new Promise((r) => setImmediate(() => setImmediate(r)));

function page({ href, answer = () => null, muted = false, player = null, mini = false, frame = false, off = "", inside = [], posted = null }) {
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
    location: { href, origin: u.origin, hostname: u.hostname, search: u.search, pathname: u.pathname, ancestorOrigins: inside },
    CSSStyleSheet: class { replaceSync(t) { this.text = t; } },
    now: 1e6, Date: { now: () => ctx.now },
    setInterval: (f, ms) => timers.push({ f, ms }),
    setTimeout: () => 0,
    fetch: (url) => { requests.push(String(url)); return Promise.resolve({ json: () => Promise.resolve(answer(String(url))) }); },
    WL_PORT: 8090, WL_TAB_ID: 3, WL_TOKEN: "secret+token/1",
  };
  if (posted) Object.assign(ctx, { WL_PORT: undefined, WL_IPC: true, ipc: { postMessage: (m) => posted.push(m) } });
  doc.adoptedStyleSheets = [];
  ctx.window = ctx;
  ctx.top = frame ? {} : ctx;
  vm.createContext(ctx);
  vm.runInContext(src.replace("/*OFF*/", off), ctx);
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

test("over the message channel each message begins with the tab's secret, and is short", async () => {
  const posted = [], long = "\u4e16".repeat(100);   // (YouTube allows 100 characters for each of them)
  const player = { getVideoData: () => ({ video_id: "abcdefghijk", title: long, author: long }), querySelector: () => null };
  const p = page({ href: YT, player, posted });
  p.ctx.WL_TOKEN = "changed by the page";
  await p.sbPoll();
  assert.strictEqual(p.requests.length, 0);
  assert.ok(posted.length > 0);
  const sent = posted.map((m) => (assert.ok(m.startsWith("secret+token/1{"), m), JSON.parse(m.slice(14)).p));
  assert.ok(sent.some((u) => u.startsWith("/api/sb/decision?") && u.includes("&title=%E4")), sent.join());
  const longest = Math.max(...posted.map((m) => m.length));
  assert.ok(longest < 3000, `${longest}: the shell takes no more than 16 KB`);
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
  await p.sbPoll();
  await p.sbPoll();
  assert.deepStrictEqual(told(), ["smallplayer"], "once, not with every look");
  assert.ok(p.requests.some((r) => r.includes("tok=secret%2Btoken%2F1") && r.includes("tab_id=3")), "with the tab's secret");
  state.mini = false;
  await p.sbPoll();
  assert.deepStrictEqual(told(), ["smallplayer", ""]);
  // On a watch page the address says it all.
  const watch = page({ href: YT, player: { getVideoData: () => ({ video_id: "abcdefghijk" }) }, mini: true });
  await watch.sbPoll();
  assert.ok(watch.requests.filter((r) => r.includes("report-title")).every((r) => r.endsWith("&playing=")));
});

test("with nothing to skip for a while it doesn't ask until then, unless you jump elsewhere", async () => {
  const p = page({ href: YT, answer: () => ({ action: "none", next_skip_in: 30 }) });
  const asked = () => p.requests.filter((r) => r.includes("/sb/decision")).length;
  const play = async (s) => { for (let i = 0; i < s * 10 / 3; i++) { p.ctx.now += 300; p.video.currentTime += 0.3; await p.sbPoll(); } };
  await p.sbPoll();
  await play(6);
  assert.ok(asked() >= 3 && asked() <= 6, `asked ${asked()} times in 6 s`);
  const before = asked();
  p.video.currentTime += 200;
  await p.sbPoll();
  assert.strictEqual(asked(), before + 1, "a jump forward");
  p.video.currentTime -= 90;
  await p.sbPoll();
  assert.strictEqual(asked(), before + 2, "a jump back");
  // A video nobody has marked anything in: quickly at first, while that is looked up.
  const u = page({ href: YT, answer: () => ({ action: "none", reason: "not cached" }) });
  const look = async (n) => { const b = u.requests.length; for (let i = 0; i < n; i++) { u.ctx.now += 300; u.video.currentTime += 0.3; await u.sbPoll(); } return u.requests.length - b; };
  assert.ok((await look(8)) >= 8 && (await look(4)) >= 2 && (await look(20)) <= 5);
  // Close to a segment it looks every time, so as not to be late.
  const q = page({ href: YT, answer: () => ({ action: "none", next_skip_in: 0.5 }) });
  for (let i = 0; i < 5; i++) { q.ctx.now += 300; q.video.currentTime += 0.01; await q.sbPoll(); }
  assert.strictEqual(q.requests.filter((r) => r.includes("/sb/decision")).length, 5);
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

test("on other sites nothing runs all the time and nothing is asked", async () => {
  const p = page({ href: "https://example.com/watch?v=abcdefghijk" });
  await tick();
  assert.deepStrictEqual([p.timers.length, p.requests.length], [0, 0]);
});

test("the holes that ads leave are closed, but not where you turned blocking off", () => {
  const hides = (o) => /adsbygoogle.*display: none/.test((page(o).ctx.document.adoptedStyleSheets[0] || {}).text || "");
  assert.ok(hides({ href: "https://news.example/" }));
  assert.ok(!hides({ href: "https://www.youtube.com/" }), "not on YouTube, which looks for that");
  const off = '"shop.example"';
  assert.ok(!hides({ href: "https://www.shop.example/", off }) && hides({ href: "https://notshop.example/", off }));
  assert.ok(!hides({ href: "https://frame.example/", off, inside: ["https://other.example", "https://shop.example"] }), "nor in a frame there");
});

test("a frame inside the page never reports its title as the tab's", async () => {
  const p = page({ href: "https://accounts.youtube.com/RotateCookiesPage", frame: true, answer: () => ({}) });
  for (const t of p.timers) t.f();
  await tick();
  assert.ok(p.requests.every((r) => !r.includes("/api/report-title")), p.requests.join("\n"));
});
