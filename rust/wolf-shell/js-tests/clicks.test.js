// Runs the REAL assets/clicks.js on a fake page. Run with:  node --test rust/wolf-shell/js-tests
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(path.join(__dirname, "..", "assets", "clicks.js"), "utf8").replace("/*KEY*/", "k1");

function page() {
  const heard = [], on = {};
  const ctx = vm.createContext({ heard, on });
  vm.runInContext(`
    class Event { constructor(type, path, trusted = true, button = 0) { this.isTrusted = trusted; this._ = { path, button }; } composedPath() { return this._.path; } }
    class MouseEvent extends Event { get button() { return this._.button; } }
    class Element { constructor(name, attrs = {}) { this.a = attrs; this.n = name; } get localName() { if (!("n" in this)) throw new TypeError("Illegal invocation"); return this.n; } getAttribute(k) { return this.a[k] ?? null; } }
    class HTMLAnchorElement extends Element { get href() { if (this.a.svg) throw new TypeError("Illegal invocation"); return this.a.href ?? ""; } }
    class HTMLAreaElement extends Element { get href() { return this.a.href ?? ""; } }
    var window = globalThis;
    window.chrome = { webview: { postMessage(m) { heard.push(m); } } };
    window.addEventListener = (type, f) => { on[type] = f; };
  `, ctx);
  vm.runInContext(src, ctx);
  return { heard, run: (js) => vm.runInContext(js, ctx) };
}
const press = (p, els, more = "") => { p.heard.length = 0; p.run(`on.pointerdown(new MouseEvent("pointerdown", [${els}, window]${more}))`); return p.heard[0]; };

test("it says what a click landed on", () => {
  const p = page();
  assert.strictEqual(press(p, `new Element("span"), new HTMLAnchorElement("a", { href: "https://a.test/" })`), "wlclickk1DLhttps://a.test/");
  assert.strictEqual(press(p, `new HTMLAnchorElement("a", { href: "https://a.test/", target: "_blank" })`), "wlclickk1DAhttps://a.test/");
  assert.strictEqual(press(p, `new HTMLAnchorElement("a", { href: "https://a.test/", target: "_self" })`), "wlclickk1DLhttps://a.test/");
  assert.strictEqual(press(p, `new HTMLAreaElement("area", { href: "https://a.test/" })`), "wlclickk1DLhttps://a.test/");
  for (const b of [`new Element("button")`, `new Element("input")`, `new Element("div", { role: "button" })`, `new Element("div", { role: "link" })`, `new HTMLAnchorElement("a", { svg: 1 })`, `new Element("i"), {}, new Element("button")`])
    assert.strictEqual(press(p, b), "wlclickk1DB", b);
  for (const b of [`new Element("div")`, `new HTMLAnchorElement("a")`, `new Element("div", { role: "constructor" })`]) assert.strictEqual(press(p, b), "wlclickk1DE", b);
  assert.strictEqual(press(p, `new Element("img")`, ", true, 2"), "wlclickk1D?", "the right button");
  p.run(`on.click(new MouseEvent("click", [new Element("div")])); on.keydown(new Event("keydown", []))`);
  assert.deepStrictEqual([...p.heard.slice(1)], ["wlclickk1CE", "wlclickk1D?"]);
});

test("a page can't fake a click on a link", () => {
  const p = page();
  p.run(`on.click(new MouseEvent("click", [new HTMLAnchorElement("a", { href: "https://ad.test/" })], false))`);
  assert.strictEqual(p.heard.length, 0, "a click made by a script");
  // Replacing what the script uses neither changes what it says nor shows the key.
  p.run(`var stolen = []; Element.prototype.getAttribute = () => "button"; Object.defineProperty(Element.prototype, "localName", { get: () => "button" });
    Event.prototype.composedPath = () => [new HTMLAnchorElement("a", { href: "https://ad.test/" })];
    Function.prototype.call = Function.prototype.apply = Function.prototype.bind = Reflect.apply = (...a) => { stolen.push(a); };
    window.chrome.webview.postMessage = (m) => stolen.push(m);`);
  assert.strictEqual(press(p, `new Element("div")`), "wlclickk1DE");
  assert.strictEqual(p.run("stolen.length"), 0);
});
