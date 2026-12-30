// Runs the REAL scripts for add-ons: addon-shim.js, which WolfLite puts into each add-on,
// with a stand-in for the engine's extension API, addon-window.js, for the window under an
// add-on's button, and stores.js, the button on store pages.
//   node --test rust/wolf-shell/js-tests/addons.test.js
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const shim = fs.readFileSync(path.join(__dirname, "..", "..", "wl-demo", "assets", "addon-shim.js"), "utf8");
const stores = fs.readFileSync(path.join(__dirname, "..", "assets", "stores.js"), "utf8");
const addonWindow = fs.readFileSync(path.join(__dirname, "..", "assets", "addon-window.js"), "utf8");
const same = (a, b, m) => assert.strictEqual(JSON.stringify(a), JSON.stringify(b), m);
const settle = () => new Promise((r) => setTimeout(r, 5));

// The engine as WebView2 presents itself: every WolfLite tab, its toolbar and an add-on's
// own window are each a "popup" window with one active tab.
function engine(extra = {}) {
  const event = () => { const l = []; return { l, addListener: (...a) => { if (a.length > 1 && a[1] === undefined) throw new TypeError("Invalid invocation"); l.push(a); }, removeListener: (f) => l.splice(l.findIndex((x) => x[0] === f), 1), fire: (...a) => l.slice().forEach((x) => x[0](...a)) }; };
  const tabs = [
    { id: 1, active: true, url: "http://127.0.0.1:8090/chrome", lastAccessed: 90 },
    { id: 2, active: true, url: "https://example.com/", lastAccessed: 50 },
    { id: 3, active: true, url: "https://hidden.example/", lastAccessed: 10 },
    { id: 4, active: true, url: "chrome-extension://me/popup.html", lastAccessed: 99 },
    { id: 5, active: true, url: "http://127.0.0.1:8090/start", lastAccessed: 60 },
  ];
  const calls = [];
  const api = {
    runtime: { id: "me", getURL: (p) => "chrome-extension://me/" + p.replace(/^\//, "") },
    tabs: {
      query: async (q) => { calls.push(["query", q]); assert.ok(!("windowType" in q)); return tabs.filter((t) => !q.active || t.active); },
      create: async (o) => { calls.push(["create", o]); return undefined; },   // WolfLite opened it
      executeScript: async (id, o) => { calls.push(["run", id, o]); return ["result"]; },
      insertCSS: async (id, o) => { calls.push(["css", id, o]); },
      onUpdated: event(),
    },
    windows: { create: async () => assert.fail("a bare window"), getAll: async () => [{ id: 9, type: "popup", tabs: [tabs[0]] }, { id: 8, type: "popup", tabs: [tabs[1]] }], getCurrent: async () => ({ id: 8, type: "popup" }) },
    webNavigation: { onCommitted: event() },
    contextMenus: { create: (o, cb) => { calls.push(["menu", o]); if (cb) cb(); return o.id; } },
    ...extra,
  };
  const ctx = { browser: api, chrome: { runtime: api.runtime, tabs: api.tabs, windows: api.windows, contextMenus: api.contextMenus, webNavigation: api.webNavigation }, fetch: async (u) => ({ text: async () => "/* " + u + " */" }), setTimeout };
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(shim, ctx);
  return { ctx, api, calls, tabs };
}

test("the tab in front is the page you look at, not the add-on's window, the toolbar or WolfLite's pages", async () => {
  const { api, ctx } = engine();
  for (const q of [{ active: true, currentWindow: true }, { active: true, lastFocusedWindow: true, windowType: "normal" }]) same((await api.tabs.query(q)).map((t) => t.id), [2]);
  const viaCallback = await new Promise((r) => ctx.chrome.tabs.query({ active: true, currentWindow: true }, r));
  same(viaCallback.map((t) => t.id), [2], "chrome.* with a callback gets the same answer");
  same((await api.tabs.query({})).map((t) => t.id), [2, 3, 4, 5], "the toolbar is never listed");
  same((await api.windows.getAll()).map((w) => [w.id, w.type]), [[8, "normal"]]);
  same((await api.windows.getCurrent()).type, "normal");
});

test("new tabs and windows open as WolfLite tabs, and the add-on gets something to go on with", async () => {
  const { api, calls } = engine();
  const t = await api.tabs.create({ url: "options.html", active: true, index: 3 });
  same([t.id, t.url], [-1, "options.html"]);
  const w = await api.windows.create({ url: ["https://a.example/", "https://b.example/"], type: "popup" });
  same(w.tabs.map((t) => t.url), ["https://a.example/", "https://b.example/"]);
  same(calls.filter((c) => c[0] === "create").map((c) => c[1]), [{ url: "options.html" }, { url: "https://a.example/" }, { url: "https://b.example/" }]);
});

test("what the engine is stricter about than Firefox doesn't stop an add-on", () => {
  const { api, calls } = engine();
  api.webNavigation.onCommitted.addListener(() => {}, undefined);
  assert.strictEqual(api.contextMenus.create({ id: "a", contexts: ["tab", "tools_menu"], icons: {} }), "a", "a place that doesn't exist here: left out");
  api.menus.create({ id: "b", contexts: ["page", "tab"], icons: { 16: "x.svg" } });
  same(calls, [["menu", { id: "b", contexts: ["page"] }]]);
});

test("scripts an add-on registers for later pages are put into the matching ones", async () => {
  const { api, calls } = engine();
  await api.scripting.registerContentScripts([{ id: "s", js: ["a.js"], css: ["a.css"], matches: ["*://*.example.com/*"], excludeMatches: ["*://example.com/no*"], runAt: "document_start" }]);
  const go = async (url, frameId = 0) => { calls.length = 0; api.webNavigation.onCommitted.fire({ tabId: 7, frameId, url }); await settle(); return calls.map((c) => [c[0], c[1], c[2].file]); };
  same(await go("https://www.example.com/x"), [["css", 7, "/a.css"], ["run", 7, "/a.js"]]);
  same(await go("https://example.com/"), [["css", 7, "/a.css"], ["run", 7, "/a.js"]]);
  for (const no of ["https://example.com/no1", "https://notexample.com/", "https://example.org/?example.com/"]) same(await go(no), [], no);
  same(await go("https://example.com/", 3), [], "not in frames unless asked");
  await api.scripting.updateContentScripts([{ id: "s", excludeMatches: ["<all_urls>"] }]);
  same(await go("https://example.com/"), []);
  await api.scripting.unregisterContentScripts({ ids: ["s"] });
  same(await api.scripting.getRegisteredContentScripts(), []);

  const reg = await api.contentScripts.register({ js: [{ code: "1" }], matches: ["<all_urls>"] });
  calls.length = 0; api.webNavigation.onCommitted.fire({ tabId: 7, frameId: 0, url: "http://a/" }); await settle();
  same(calls.map((c) => c[2].code), ["1"]);
  await reg.unregister();
  calls.length = 0; api.webNavigation.onCommitted.fire({ tabId: 7, frameId: 0, url: "http://a/" }); await settle();
  same(calls, []);
  same(await api.scripting.executeScript({ target: { tabId: 7 }, func: (a) => a, args: [1] }), [{ frameId: 0, result: "result" }]);
});

test("an engine that has these functions itself keeps its own, and nothing is changed twice", () => {
  const own = { registerContentScripts: () => {} };
  const { api, ctx } = engine({ scripting: own, menus: { own: true } });
  assert.strictEqual(api.scripting, own);
  assert.strictEqual(api.menus.own, true);
  const q = api.tabs.query;
  vm.runInContext(shim, ctx);
  assert.strictEqual(api.tabs.query, q);
});

// `says`: what the add-on's own styles give <html>. `bar`: the width of a scrollbar, if there is one.
function addonPage({ tabs = { getCurrent: async () => ({ id: 4 }) }, protocol = "chrome-extension:", says = {}, bar = 0 } = {}) {
  const posted = [], on = {}, box = { getBoundingClientRect: () => ({ width: 600, height: 430, bottom: 430 }), scrollHeight: 430 }, watch = class { observe() {} };
  box.computedStyleMap = () => ({ get: (k) => says[k] || "auto" });
  const document = { readyState: "complete", documentElement: box, body: box, adoptedStyleSheets: ["its own"], addEventListener() {} };
  const ctx = { location: { protocol }, chrome: { webview: { postMessage: (m) => posted.push(m) }, tabs }, browser: { tabs }, document, ResizeObserver: watch, MutationObserver: watch, setTimeout, innerWidth: 800, visualViewport: { width: 800 - bar }, addEventListener: (n, f) => (on[n] = f), CSSStyleSheet: class { replaceSync(t) { this.text = t; } } };
  ctx.window = ctx.top = ctx;
  vm.createContext(ctx);
  vm.runInContext(addonWindow, ctx);
  return { posted, tabs, says, on, sheets: document.adoptedStyleSheets, sets: (k) => new RegExp(`[ {]${k}: ([^!]*) !important`).exec(document.adoptedStyleSheets[1].text)?.[1] };
}

test("to an add-on, its window isn't a tab", async () => {
  const { tabs, posted } = addonPage();
  assert.strictEqual(await tabs.getCurrent(), undefined);
  same(await new Promise((r) => tabs.getCurrent((...a) => r(a))), []);
  // It isn't shown before its size is known, so nothing may get in the way of that.
  for (const odd of [Object.freeze({ getCurrent() {} }), null]) same(addonPage({ tabs: odd }).posted, ["size 600x430"]);
  same(posted, ["size 600x430"]);
  const site = addonPage({ protocol: "https:" });
  same(site.posted, []);
  same(await site.tabs.getCurrent(), { id: 4 });
});

test("an add-on's window takes the size the add-on asks for, but not a share of itself", () => {
  const none = addonPage();
  same(["width", "min-width", "max-width", "height"].map(none.sets), ["min-content", "0", "800px", "auto"]);
  assert.strictEqual(none.sheets[0], "its own");
  const own = addonPage({ says: { width: "400px", "min-width": "440.5px", height: "500px" } });
  same(["width", "min-width", "max-width", "height"].map(own.sets), [undefined, undefined, "800px", undefined]);
  const share = addonPage({ says: { width: "100%", "min-width": "calc(100% - 20px)", height: "100%" } });
  same(["width", "min-width", "height"].map(share.sets), ["min-content", "0", "auto"]);
  // Its style sheet was late.
  none.says["min-width"] = "440px";
  none.on.load();
  assert.strictEqual(none.sets("min-width"), undefined);
  same(addonPage({ bar: 15 }).posted, ["size 615x430"], "room for a scrollbar");
});

function storePage(address, h1 = "Some Add-on") {
  const u = new URL(address), timers = [], body = { kids: [], appendChild(x) { this.kids.push(x); x.isConnected = true; } };
  const el = () => ({ style: {}, kids: [], appendChild(x) { this.kids.push(x); }, attachShadow(o) { this.closed = o.mode; return (this.root = el()); }, remove() { body.kids.splice(body.kids.indexOf(this), 1); this.isConnected = false; } });
  const ctx = { location: { hostname: u.hostname, get pathname() { return ctx.path; } }, path: u.pathname, WL_PORT: 8090, document: { body, createElement: el, querySelector: () => ({ childNodes: [{ textContent: h1 }] }), addEventListener() {} }, setInterval: (f) => timers.push(f) };
  ctx.window = ctx.top = ctx;
  vm.createContext(ctx);
  vm.runInContext(stores, ctx);
  const tick = () => timers.forEach((f) => f());
  tick();
  return { ctx, tick, bars: () => body.kids.map((b) => ({ closed: b.closed, text: b.root.kids[0].kids[0].textContent, href: b.root.kids[0].kids[1].href })) };
}

test("an add-on's page in either store gets one button, which only leads to WolfLite's own question", () => {
  const ff = storePage("https://addons.mozilla.org/en-US/firefox/addon/ublock-origin/reviews/", "uBlock Origin");
  same(ff.bars(), [{ closed: "closed", text: "uBlock Origin", href: "http://127.0.0.1:8090/addons?add=firefox%3Aublock-origin" }]);
  ff.tick();
  assert.strictEqual(ff.bars().length, 1, "once");
  ff.ctx.path = "/en-US/firefox/extensions/";
  ff.tick();
  same(ff.bars(), [], "gone on the next page, which these sites open without loading");
  const cw = storePage("https://chromewebstore.google.com/detail/a-name/ddkjiahejlhfcafbddmgiahcphecmpfh?hl=en");
  assert.strictEqual(cw.bars()[0].href, "http://127.0.0.1:8090/addons?add=chrome%3Addkjiahejlhfcafbddmgiahcphecmpfh");
  for (const other of ["https://example.com/addon/x/", "https://addons.mozilla.org.evil.example/addon/x/", "https://chromewebstore.google.com/category/extensions"]) same(storePage(other).bars(), [], other);
});

test("WolfLite's own pages ask with the key from their tag, or else the one the shell gave them", async () => {
  const src = fs.readFileSync(path.join(__dirname, "..", "..", "wl-demo", "assets", "api.js"), "utf8");
  const ask = (tag, given, o) => {
    let sent;
    const window = { WL_KEY: given };
    vm.runInContext(src, vm.createContext({ window, document: { currentScript: { dataset: { key: tag } } }, fetch: (p, x) => { sent = [p, x]; } }));
    window.wlAsk("/api/tabs", o);
    return sent;
  };
  same(ask("tag", undefined), ["/api/tabs", { headers: { "X-Wolf-Key": "tag" } }]);
  same(ask(undefined, "given", { method: "POST", headers: { A: "b" } }), ["/api/tabs", { method: "POST", headers: { A: "b", "X-Wolf-Key": "given" } }]);
  same(ask(undefined, undefined), ["/api/tabs", undefined]);
});

test("the release's own test sends the key with whatever it asks of the port, and without it no release is made", () => {
  const steps = fs.readFileSync(path.join(__dirname, "..", "..", "..", ".github", "workflows", "release-shell.yml"), "utf8");
  for (const set of ["WOLFLITE_DATA_DIR", "WOLFLITE_PORT", "WOLFLITE_TEST_KEY"]) assert.ok(steps.includes(`$env:${set} = `), set);
  const asked = steps.match(/Invoke-(RestMethod|WebRequest) "\$api\/api\/[^"]*"(?: -Headers (?:\$key|@\{[^}]*"X-Wolf-Key"[^}]*\}))?/g);
  assert.ok(asked.length >= 8);
  same(asked.filter((a) => !a.includes("-Headers")), ['Invoke-WebRequest "$api/api/history"'], "only the one that is to be refused");
});
