// Runs the REAL wl-demo/assets/api.js. Run with:
//   node --test rust/wolf-shell/js-tests/search.test.js
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const window = {};
vm.runInNewContext(fs.readFileSync(path.join(__dirname, "..", "..", "wl-demo", "assets", "api.js"), "utf8"), { window, document: { currentScript: { dataset: {} } } });
const START = "/api/search?q=";
const asked = (text) => {
  const p = window.wlSearchPath(text);
  assert.ok(p.startsWith(START));
  return p.slice(START.length);
};

test("a search asks for exactly what you typed", () => {
  assert.strictEqual(asked("a&b #1 100% c++"), "a%26b%20%231%20100%25%20c%2B%2B");
  for (const text of ["オオカミ", "🐺 é", "%s", "wolf\u{e000}"]) assert.strictEqual(decodeURIComponent(asked(text)), text);
  assert.strictEqual(asked("  wolf \n"), "wolf");
});

test("half a character is left out", () => {
  assert.strictEqual(asked("wolf \ud83d!"), "wolf%20!");
  assert.strictEqual(asked("\udc3awolf\ud83d"), "wolf");
});

test("a very long text still fits in one request", () => {
  const long = asked("🐺".repeat(5000));
  assert.ok(START.length + long.length < 16000, String(long.length));
  assert.strictEqual(decodeURIComponent(long), "🐺".repeat(1000));
});
