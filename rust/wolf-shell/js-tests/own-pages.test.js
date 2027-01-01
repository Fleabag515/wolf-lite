// Runs the REAL api.js: which addresses WolfLite's own pages link to.
// Run with:  node --test rust/wolf-shell/js-tests
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(path.join(__dirname, "..", "..", "wl-demo", "assets", "api.js"), "utf8");

function page(protocol, host) {
  const ctx = vm.createContext({ URL, location: { protocol, host }, document: { currentScript: { dataset: {} } }, addEventListener() {} });
  vm.runInContext("var window = globalThis;", ctx);
  vm.runInContext(src, ctx);
  return ctx;
}
const linux = page("wolf:", "localhost"), windows = page("http:", "127.0.0.1:8090");

test("its own pages are links, written as the engine writes them", () => {
  for (const p of ["start", "history", "settings", "about", "import", "bookmarks", "addons", "passwords"]) {
    assert.strictEqual(linux.wlSafeUrl("wolf://localhost/" + p), "wolf://localhost/" + p);
    assert.strictEqual(windows.wlOwn("http://127.0.0.1:8090/" + p), "http://127.0.0.1:8090/" + p);
  }
  assert.strictEqual(linux.wlOwn(" WOLF://LOCALHOST/settings#dim "), "wolf://localhost/settings#dim");
  assert.strictEqual(linux.wlOwn("wolf://localhost/start?q=a b"), "wolf://localhost/start?q=a%20b");
});

test("nothing else under the scheme is", () => {
  for (const no of [
    "wolf://localhost/api/history", "wolf://localhost/settings/../api/history", "wolf://localhost/chrome", "wolf://localhost/", "wolf://localhost", "wolf:settings",
    "wolf://localhost/settings/x", "wolf://localhost/settingsx", "wolf://localhost.evil.test/settings", "wolf://localhost@evil.test/settings", "wolf://evil.test@localhost/settings",
    "wolf://localhost:80/settings", "wolf://localhost/settings and more", "settings", "", undefined,
  ]) {
    assert.strictEqual(linux.wlOwn(no), "", String(no));
    assert.strictEqual(linux.wlSafeUrl(no), "#", String(no));
  }
  assert.strictEqual(linux.wlOwn("http://127.0.0.1:8090/settings"), "");
  assert.strictEqual(windows.wlOwn("wolf://localhost/settings"), "");
  assert.strictEqual(windows.wlOwn("http://127.0.0.1:8091/settings"), "");
});

test("websites and an empty page are links, scripts and files are not", () => {
  for (const yes of ["https://example.com/a?b#c", "HTTP://example.com/", "about:blank"]) assert.strictEqual(linux.wlSafeUrl(yes), yes);
  for (const no of ["javascript:alert(1)", "data:text/html,x", "file:///etc/passwd", "about:config", " javascript:alert(1)", "blob:wolf://localhost/x"]) assert.strictEqual(linux.wlSafeUrl(no), "#", no);
});
