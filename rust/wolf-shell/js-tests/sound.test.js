// Runs the REAL assets/sound.js on a fake page. Run with:  node --test rust/wolf-shell/js-tests
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(path.join(__dirname, "..", "assets", "sound.js"), "utf8").replace("/*KEY*/", "k1");

// `heard()` gives what the script said since it was last asked, without the "wlsoundk1".
function page({ frame = false } = {}) {
  const all = [];
  const ctx = vm.createContext({ all });
  vm.runInContext(`
    var window = globalThis, listeners = {};
    window.top = ${frame ? "{}" : "window"};
    window.webkit = { messageHandlers: { ipc: { postMessage(m) { all.push(m); } } } };
    window.addEventListener = (type, f) => { (listeners[type] ??= []).push(f); };
    // One in the page is heard of by the window first (capture), one that isn't only by itself.
    window.HTMLMediaElement = class {
      constructor(more = {}) { Object.assign(this, { paused: true, ended: false, muted: false, volume: 1, readyState: 4, srcObject: null, attached: true, on: {} }, more); }
      addEventListener(type, f) { (this.on[type] ??= []).push(f); }
      fire(type) { if (this.attached) (listeners[type] ?? []).forEach(f => f({ type, target: this })); (this.on[type] ?? []).forEach(f => f({ type, target: this })); }
      play(...args) { if (this.broken) throw this.broken; this.paused = false; return this.promise ??= { started: this, args }; }
      pause() { this.paused = true; this.fire("pause"); }
      set(more) { Object.assign(this, more); this.fire("volumechange"); }
      autoplay() { this.paused = false; this.fire("play"); this.fire("playing"); return this; }
    };
    window.AudioContext = class { constructor(o) { this.o = o; } };
  `, ctx);
  vm.runInContext(src, ctx);
  let at = 0;
  return {
    all,
    run: (js) => vm.runInContext(js, ctx),
    heard() { const m = all.slice(at).map((s) => { assert.ok(s.startsWith("wlsoundk1"), s); return s.slice(9); }); at = all.length; return m.join(""); },
  };
}

test("what can be heard and what can't", () => {
  const p = page();
  assert.strictEqual(p.all[0], "wlsoundk1N", "another page is there");
  assert.strictEqual(p.heard(), "N?");
  p.run("var v = new HTMLMediaElement({ muted: true }).autoplay()");
  assert.strictEqual(p.heard(), "S", "muted by the page");
  p.run("v.set({ muted: false })");
  assert.strictEqual(p.heard(), "L");
  p.run("v.set({ volume: 0 })");
  assert.strictEqual(p.heard(), "S");
  p.run("v.set({ volume: 1 }); v.fire('playing'); v.fire('volumechange')");
  assert.strictEqual(p.heard(), "L", "said once");
  p.run("v.pause()");
  assert.strictEqual(p.heard(), "?");
  p.run("v.readyState = 1; v.autoplay()");
  assert.strictEqual(p.heard(), "", "still loading: not known");
  p.run("v.readyState = 4; v.fire('playing')");
  assert.strictEqual(p.heard(), "L");
  p.run("v.ended = true; v.fire('ended')");
  assert.strictEqual(p.heard(), "?");
});

test("one of several is enough", () => {
  const p = page();
  p.run("var a = new HTMLMediaElement({ muted: true }).autoplay()");
  p.heard();
  p.run("var b = new HTMLMediaElement().autoplay()");
  assert.strictEqual(p.heard(), "L");
  p.run("b.pause()");
  assert.strictEqual(p.heard(), "S");
});

test("one that isn't in the page counts too, and play() does what it did", () => {
  const p = page();
  p.run("var a = new HTMLMediaElement({ attached: false }), r = a.play(1, 2)");
  assert.strictEqual(p.heard(), "N?L");
  assert.strictEqual(p.run("r === a.promise && r.started === a && r.args.join() === '1,2'"), true, "the page's own promise");
  p.run("a.pause()");
  assert.strictEqual(p.heard(), "?");
  p.run("a.broken = new RangeError('no')");
  assert.strictEqual(p.run("try { a.play(); 'nothing' } catch (e) { e === a.broken }"), true);
  assert.strictEqual(p.heard(), "");
});

test("WebAudio and calls: it can't be known", () => {
  let p = page();
  p.run("var v = new HTMLMediaElement({ muted: true }).autoplay()");
  assert.strictEqual(p.heard(), "N?S");
  assert.strictEqual(p.run("var c = new AudioContext({ rate: 1 }); c instanceof AudioContext && c.o.rate"), 1);
  assert.strictEqual(p.heard(), "?");
  p.run("v.set({ muted: false }); v.set({ muted: true })");
  assert.strictEqual(p.heard(), "L?", "never S again");

  p = page();
  p.run("new HTMLMediaElement({ muted: true, srcObject: {} }).autoplay()");
  assert.strictEqual(p.heard(), "N?");
});

test("back to a page that was kept", () => {
  const p = page();
  p.run("var v = new HTMLMediaElement({ muted: true }).autoplay()");
  p.heard();
  p.run("listeners.pageshow.forEach(f => f({ persisted: false }))");
  assert.strictEqual(p.heard(), "");
  p.run("listeners.pageshow.forEach(f => f({ persisted: true }))");
  assert.strictEqual(p.heard(), "NS");
});

test("a frame only says that something can be heard, once", () => {
  const p = page({ frame: true });
  p.run("var v = new HTMLMediaElement({ muted: true }).autoplay()");
  assert.strictEqual(p.heard(), "");
  p.run("v.set({ muted: false }); v.pause(); v.autoplay(); new HTMLMediaElement().autoplay()");
  assert.strictEqual(p.heard(), "F");
});

test("without WolfLite's channel it does nothing", () => {
  const ctx = vm.createContext({});
  vm.runInContext("var window = globalThis; window.HTMLMediaElement = class { play() {} }; var before = HTMLMediaElement.prototype.play;", ctx);
  vm.runInContext(src, ctx);
  assert.strictEqual(vm.runInContext("HTMLMediaElement.prototype.play === before", ctx), true);
});
