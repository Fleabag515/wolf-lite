// What the address bar and the start page take for an address: the REAL wl-demo/assets/suggest.js.
//   node --test rust/wolf-shell/js-tests/address.test.js
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const window = {};
vm.runInNewContext(fs.readFileSync(path.join(__dirname, "../../wl-demo/assets/suggest.js"), "utf8"), { window, URL });

test("what was typed or pasted is opened as the address it is", () => {
  for (const [typed, opens] of [
    ["http://a.test/plain with space", "http://a.test/plain%20with%20space"],
    ["  https://a.test/x?q=a b#c d ", "https://a.test/x?q=a%20b#c%20d"],
    ["HTTP://EXAMPLE.COM/x", "http://example.com/x"],
    ["httpbin.org", "https://httpbin.org/"],
    ["example.com?q=1", "https://example.com/?q=1"],
    ["example.com:8443/a", "https://example.com:8443/a"],
    ["localhost:3000", "http://localhost:3000/"],
    ["127.0.0.1:8080/x", "http://127.0.0.1:8080/x"],
    ["[::1]:8080", "http://[::1]:8080/"],
    ["[2001:db8::1]", "https://[2001:db8::1]/"],
    ["127.example.com", "https://127.example.com/"],
    ["m\u00fcnchen.de", "https://xn--mnchen-3ya.de/"],
    ["\u043f\u0440\u0438\u043c\u0435\u0440.\u0440\u0444", "https://xn--e1afmkfd.xn--p1ai/"],
  ]) assert.strictEqual(window.wlAddress(typed), opens, typed);
});

test("anything else is searched for", () => {
  for (const typed of ["", "wolf", "what is example.com", "example.com what is it", "localhost is what", "a@b.test", "javascript:alert(1)", "file:///etc/passwd", "http://", "http://a b/", "[1]", "1.2.3.4.5", "c++", "note: this"])
    assert.strictEqual(window.wlAddress(typed), "", typed);
});
