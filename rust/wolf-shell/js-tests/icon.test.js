// Runs the REAL assets/icon.js with a fake page. Run with:  node --test rust/wolf-shell/js-tests
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(path.join(__dirname, "..", "assets", "icon.js"), "utf8");

function page(links, { href = "https://a.test/x", frame = false, windows = false, readyState = "complete" } = {}) {
  const said = [], events = {}, timers = [], u = new URL(href);
  const on = (name, f) => (events[name] ||= []).push(f);
  const p = { said, links, now: 1000, changed: null, observed: new Map() };
  // What the DOM gives for <link rel sizes type media href>
  const dom = (l) => l.dom ||= ({ rel: "icon", type: "", media: "", ...l, href: new URL(l.href, href).href, getAttribute: (n) => l[n] ?? null });
  const to = { postMessage: (m) => said.push(m) };
  const ctx = {
    document: {
      readyState, head: { is: "head" }, body: { is: "body" }, documentElement: { is: "html" }, addEventListener: on,
      querySelectorAll: (q) => (assert.strictEqual(q, "link[rel][href]"), p.links.map(dom)),
    },
    location: { protocol: u.protocol, origin: u.origin }, performance: { now: () => p.now },
    MutationObserver: class { constructor(f) { p.changed = f; } observe(e, o) { p.observed.set(e, o); } },
    matchMedia: (m) => ({ matches: m === "(prefers-color-scheme: light)" }),
    addEventListener: on,
    setTimeout: (f, ms, ...a) => timers.push({ at: p.now + ms, f: () => f(...a) }),
    clearTimeout: (id) => { if (id) timers[id - 1].f = null; },
  };
  if (windows) ctx.chrome = { webview: to }; else ctx.webkit = { messageHandlers: { wlIcon: to } };
  ctx.window = ctx;
  ctx.top = frame ? {} : ctx;
  vm.createContext(ctx);
  p.ctx = ctx;
  p.run = () => vm.runInContext(src, ctx);
  p.fire = (name) => (events[name] || []).forEach((f) => f());
  // Time passes; every ms, `each` is done.
  p.wait = (ms, each) => {
    for (let i = 0; i < ms; i++) {
      p.now++;
      if (each) each();
      for (const t of timers) if (t.f && t.at <= p.now) { const f = t.f; t.f = null; f(); }
    }
  };
  p.run();
  return p;
}
const picks = (links, o) => page(links, o).said[0].split("\n")[1];
const A = "https://a.test";

test("the best of several icons is picked", () => {
  const png = (n) => ({ href: `/${n}.png`, sizes: `${n}x${n}` });
  assert.strictEqual(picks([png(16), png(32), png(256)]), A + "/32.png");
  assert.strictEqual(picks([png(16), png(256)]), A + "/16.png");
  assert.strictEqual(picks([{ href: "/many.ico", sizes: "16x16 32x32 48x48" }, png(48)]), A + "/many.ico");
  for (const svg of [{ href: "/i", type: "image/svg+xml" }, { href: "/i.svg" }, { href: "/i.SVG?v=1#x" }, { href: "data:image/svg+xml,x" }]) {
    assert.strictEqual(picks([svg, png(32)]), new URL(svg.href, A).href);
  }
  assert.strictEqual(picks([{ href: "/i.png?x=.svg" }, png(32)]), A + "/32.png", "only its name counts");
  assert.strictEqual(picks([{ href: "/plain.png" }, png(64)]), A + "/plain.png");
  assert.strictEqual(picks([{ href: "/first.png" }, { href: "/last.png" }]), A + "/last.png");
});

test("what is an icon and what isn't", () => {
  for (const rel of ["icon", "shortcut icon", "SHORTCUT ICON", "Icon", "alternate  icon"]) assert.strictEqual(picks([{ rel, href: "/i.png" }]), A + "/i.png", rel);
  for (const rel of ["apple-touch-icon", "mask-icon", "stylesheet", "fluid-icon", "iconic"]) assert.strictEqual(picks([{ rel, href: "/i.png" }]), "", rel);
  assert.strictEqual(picks([{ href: "/light.png", media: "(prefers-color-scheme: light)" }, { href: "/dark.png", media: "(prefers-color-scheme: dark)" }]), A + "/light.png");
});

test("one that would be refused is passed over", () => {
  for (const kind of ["png", "jpeg", "gif", "webp", "x-icon", "svg+xml"]) assert.strictEqual(picks([{ href: `data:image/${kind},x` }]), `data:image/${kind},x`);
  for (const href of ["data:image/avif;base64,x", "data:image/svg+xmlx,x", "data:image/png", "http://a.test/i.svg", "javascript:x", "blob:https://a.test/1", "file:///i.svg", "data:text/html,x", "data:image/svg+xml," + "x".repeat(102400), "/" + "x".repeat(2048) + ".svg"]) {
    assert.strictEqual(picks([{ href: "/ok.png" }, { href, type: "image/svg+xml" }]), A + "/ok.png", href.slice(0, 30));
    assert.strictEqual(picks([{ href }]), "");
  }
  assert.strictEqual(picks([{ href: "http://cdn.test/i.png" }], { href: "http://a.test/" }), "http://cdn.test/i.png");
});

test("it says the page's origin, and that there is none", () => {
  assert.deepStrictEqual(page([]).said, ["wlicon" + A + "\n"]);
  assert.deepStrictEqual(page([{ href: "/i.png" }], { windows: true, href: "http://a.test:81/b" }).said, ["wliconhttp://a.test:81\nhttp://a.test:81/i.png"]);
});

test("nothing from a frame, or from what is no website", () => {
  assert.deepStrictEqual(page([{ href: "/i.png" }], { frame: true }).said, []);
  assert.deepStrictEqual(page([{ href: "/i.png" }], { href: "file:///x.html" }).said, []);
});

test("at the beginning, at the end, and when the page is back", () => {
  const p = page([{ href: "/1.png" }], { readyState: "loading" });
  assert.strictEqual(p.said.length, 0);
  p.fire("DOMContentLoaded");
  p.fire("load");
  p.fire("pageshow");
  assert.strictEqual(p.said.length, 3);
  const { document } = p.ctx, seen = (e) => p.observed.get(e);
  assert.deepStrictEqual([...seen(document.head).attributeFilter], ["href", "rel", "sizes", "type", "media"]);
  assert.ok(seen(document.head).subtree && seen(document.body).childList && !seen(document.body).subtree);
  assert.ok(seen(p.links[0].dom).attributes, "the icon itself, wherever it is");
  p.run();   // (the shell runs it again after going back)
  assert.strictEqual(p.said.length, 4, "it says it once more, and isn't there twice");
  p.fire("pageshow");
  assert.strictEqual(p.said.length, 5);
});

test("an element of the page can't pass for the script", () => {
  const p = page([], { readyState: "loading" });
  p.ctx.wlIconAgain = {};
  p.run();
  p.fire("DOMContentLoaded");
  assert.ok(p.said.length > 0);
});

test("a page that changes its icon all the time", () => {
  const p = page([{ href: "/0.png" }]);
  p.wait(6000);
  p.said.length = 0;
  let n = 0;
  const change = () => { p.links = [{ href: `/${++n}.png` }]; p.changed(); };
  for (let i = 0; i < 100; i++) p.wait(10, i % 10 ? change : null);   // for one second
  assert.strictEqual(p.said.length, 3, "the first three, after 300 ms each");
  p.wait(20000);
  assert.strictEqual(p.said.length, 4, "and the last one some 5 s later");
  assert.strictEqual(p.said[3], `wlicon${A}\n${A}/${n}.png`);
  p.changed();
  p.wait(20000);
  assert.strictEqual(p.said.length, 4, "something else in the head changed");
  for (let i = 0; i < 60000; i++) p.wait(1, i % 10 ? null : change);   // for a minute
  assert.ok(p.said.length > 14 && p.said.length <= 4 + 3 + 12, `${p.said.length - 4} in a minute`);
});

test("an icon that a script swaps right after loading is not late", () => {
  const p = page([{ href: "/1.png" }], { readyState: "loading" });
  p.fire("DOMContentLoaded");
  p.wait(50);
  p.links = [{ href: "/2.png" }];
  p.changed();
  p.fire("load");
  p.links = [{ href: "/3.png" }];
  p.changed();
  p.wait(301);
  assert.strictEqual(p.said.at(-1), `wlicon${A}\n${A}/3.png`);
});

test("another head is looked at as well", () => {
  const p = page([]);
  p.ctx.document.head = { is: "another" };
  p.links = [{ href: "/new.png" }];
  p.changed();
  p.wait(301);
  assert.ok(p.observed.get(p.ctx.document.head).subtree);
  assert.strictEqual(p.said.at(-1), `wlicon${A}\n${A}/new.png`);
});

test("the next best one is said too, in case the best isn't there", () => {
  const both = (links) => page(links).said[0].split("\n").slice(1);
  assert.deepStrictEqual(both([{ href: "/16.png", sizes: "16x16" }, { href: "/gone.svg" }, { href: "/32.png", sizes: "32x32" }]), [A + "/gone.svg", A + "/32.png"]);
  assert.deepStrictEqual(both([{ href: "/i.png" }, { href: "/i.png" }]), [A + "/i.png"], "not the same one twice");
  const big = (c) => ({ href: "data:image/png," + c.repeat(60000) });
  assert.strictEqual(both([big("a"), big("b")]).length, 1, "both would be too much");
});
