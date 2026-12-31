// Runs the part of the REAL toolbar page (wl-demo/assets/chrome.html) that loads the icons of
// tabs, with a fake page and a clock of its own.  node --test rust/wolf-shell/js-tests
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const html = fs.readFileSync(path.join(__dirname, "..", "..", "wl-demo", "assets", "chrome.html"), "utf8");
const src = html.slice(html.indexOf("const REST ="), html.indexOf("function makeTab(t)"));

/* `pictures`: address -> how many ms it holds up the page, or null if there is none.
   `answer`: what /api/tabs/icon says for a tab. */
function toolbar(pictures, answer) {
  const timers = new Map(), loaded = [];
  let now = 0, ids = 0;
  const p = { loaded, hidden: false, frames: [] };
  const element = (kind) => ({
    kind, remove() {}, getContext: () => ({ drawImage() {} }), naturalWidth: 32, naturalHeight: 32,
    contentDocument: { createElement: element },
    set src(a) {
      loaded.push(a);
      ctx.setTimeout(() => {
        const ms = pictures(a);
        if (ms == null) return this.onerror();
        now += ms;
        this.onload();
      }, 10);
    },
  });
  const ctx = {
    document: { createElement: element, body: { append(f) { p.frames.push(f); ctx.setTimeout(() => f.onload()); } }, get hidden() { return p.hidden; } }, performance: { now: () => now }, devicePixelRatio: 1,
    favOrigin: (u) => new URL(u).origin, icon: (n) => n, api: async (u) => answer(+u.split("=")[1]),
    setTimeout: (f, ms = 0, ...a) => (timers.set(++ids, { at: now + ms, f: () => f(...a) }), ids),
    setInterval: (f, every) => (timers.set(++ids, { at: now + every, f, every }), ids),
    clearTimeout: (id) => timers.delete(id), clearInterval: (id) => timers.delete(id),
  };
  vm.createContext(ctx);
  vm.runInContext(src, ctx);
  p.tab = (id, url) => {
    const slot = { shows: "", set innerHTML(v) { this.shows = v; }, replaceChildren(c) { this.shows = c.kind; } };
    const el = { dataset: {}, isConnected: true, querySelector: () => slot };
    return { el, slot, set: (n, u = url) => ctx.setFav(el, { id, url: u, icon: n }) };
  };
  // Time passes, in steps as timers come due.
  p.wait = async (ms) => {
    const end = now + ms;
    for (;;) {
      for (let i = 0; i < 20; i++) await null;
      const [id, t] = [...timers].filter(([, t]) => t.at <= end).sort((a, b) => a[1].at - b[1].at)[0] || [];
      if (!t) break;
      now = Math.max(now, t.at);
      if (t.every) t.at = now + t.every; else timers.delete(id);
      t.f();
    }
    now = Math.max(now, end);
  };
  p.timers = timers;
  return p;
}
const icons = (...a) => ({ site: "https://a.test", icons: a, wait: 0 });
const A = "https://a.test/x";

test("the first icon that is there is shown", async () => {
  const p = toolbar((a) => (a === "gone" ? null : 0), () => icons("gone", "good", "favicon")), t = p.tab(1, A);
  t.set(1);
  assert.strictEqual(t.slot.shows, "globe");
  await p.wait(100);
  assert.deepStrictEqual([t.slot.shows, p.loaded], ["canvas", ["gone", "good"]]);
  t.set(2, "https://b.test/");
  assert.strictEqual(t.slot.shows, "globe", "another site: at once");
  await p.wait(5000);
  assert.strictEqual(t.slot.shows, "globe", "the answer is for a site that is gone");
  assert.strictEqual(p.timers.size, 0, "nothing goes on");
});

test("for an encrypted site nothing unencrypted is loaded, wherever its icon redirects to", async () => {
  for (const [url, says] of [[A, /^<meta http-equiv="Content-Security-Policy" content="img-src https: data:">$/], ["http://a.test/", /^<p>$/]]) {
    const p = toolbar(() => 0, () => ({ ...icons("i"), site: new URL(url).origin })), t = p.tab(1, url);
    t.set(1);
    await p.wait(100);
    assert.strictEqual(t.slot.shows, "canvas");
    assert.match(p.frames[0].srcdoc, says);
    assert.strictEqual(p.frames[0].credentialless, true, "nor with the cookies of the tabs, in WebView2");
  }
});

test("a site whose icons hold up the toolbar for 2 s in total has none for ten minutes", async () => {
  const p = toolbar((a) => (a === "slow" ? 900 : 0), (id) => (id === 1 ? icons("slow") : { site: "https://calm.test", icons: ["calm"], wait: 0 }));
  const t = p.tab(1, A), calm = p.tab(2, "https://calm.test/");
  for (let n = 1; n <= 40; n++) { t.set(n); await p.wait(5000); }
  assert.ok(p.loaded.length >= 3 && p.loaded.length <= 5, `${p.loaded.length} of 40 were loaded`);
  assert.strictEqual(t.slot.shows, "globe");
  calm.set(1);
  await p.wait(1000);
  assert.strictEqual(calm.slot.shows, "canvas", "others have theirs");
  const before = p.loaded.length;
  await p.wait(610000);
  assert.strictEqual(p.loaded.length, before + 1, "then it is tried again");
  assert.strictEqual(t.slot.shows, "canvas");
});

test("a site that hides behind ever new names is stopped too", async () => {
  let site = "";
  const p = toolbar(() => 1900, () => ({ site, icons: ["slow"], wait: 0 })), t = p.tab(1, A);
  for (let n = 1; n <= 50; n++) { site = `https://h${n}.test`; t.set(n, site + "/"); await p.wait(6000); }
  assert.ok(p.loaded.length >= 5 && p.loaded.length <= 8, `${p.loaded.length} of 50 were loaded`);
});

test("late timers of a toolbar that isn't seen are nobody's fault", async () => {
  const p = toolbar(() => 3000, () => icons("i")), t = p.tab(1, A);
  p.hidden = true;
  for (let n = 1; n <= 10; n++) { t.set(n); await p.wait(5000); }
  assert.strictEqual(p.loaded.length, 10);
});

test("told to wait, it asks again then", async () => {
  let wait = 600;
  const p = toolbar(() => 0, () => (wait ? { site: "https://a.test", icons: [], wait } : icons("i"))), t = p.tab(1, A);
  t.set(1);
  await p.wait(599000);
  wait = 0;
  assert.deepStrictEqual([t.slot.shows, p.loaded.length], ["globe", 0]);
  await p.wait(2000);
  assert.strictEqual(t.slot.shows, "canvas");
});
