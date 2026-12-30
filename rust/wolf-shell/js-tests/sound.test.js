// Runs the REAL assets/sound.js on a fake page. Run with:  node --test rust/wolf-shell/js-tests
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const src = fs.readFileSync(path.join(__dirname, "..", "assets", "sound.js"), "utf8").replace("/*KEY*/", "k1");

// `heard()` gives what the script said since it was last asked, without the "wlsoundk1NAME:".
function page() {
  const all = [];
  const ctx = vm.createContext({ all });
  vm.runInContext(`
    var window = globalThis, listeners = {};
    window.webkit = { messageHandlers: { ipc: { postMessage(m) { all.push(m); } } } };
    window.addEventListener = (type, f) => { (listeners[type] ??= []).push(f); };
    window.EventTarget = class { on = {}; addEventListener(type, f) { (this.on[type] ??= []).push(f); } hear(e) { (this.on[e.type] ?? []).forEach(f => f(e)); } };
    window.Event = class { constructor(type, target) { this.type = type; this._ = target; } get target() { return this._; } };
    window.AudioTrackList = class { constructor(n) { this.n = n; } get length() { return this.n; } };
    // One in the page is heard of by the window first (capture), one that isn't only by itself.
    window.HTMLMediaElement = class extends EventTarget {
      #s;
      constructor(more = {}) { super(); this.#s = { paused: true, ended: false, muted: false, volume: 1, readyState: 4, srcObject: null, tracks: 1, attached: true, ...more }; }
      get paused() { return this.#s.paused; }  get ended() { return this.#s.ended; }  get muted() { return this.#s.muted; }  get volume() { return this.#s.volume; }
      get readyState() { return this.#s.readyState; }  get srcObject() { return this.#s.srcObject; }  get audioTracks() { return new AudioTrackList(this.#s.tracks); }
      is(more) { Object.assign(this.#s, more); }
      fire(type) { const e = new Event(type, this); if (this.#s.attached) (listeners[type] ?? []).forEach(f => f(e)); this.hear(e); }
      play(...args) { if (this.broken) throw this.broken; this.is({ paused: false }); return this.promise ??= { started: this, args }; }
      pause() { this.is({ paused: true }); this.fire("pause"); }
      set(more) { this.is(more); this.fire("volumechange"); }
      autoplay() { this.is({ paused: false }); this.fire("play"); this.fire("playing"); return this; }
    };
    window.BaseAudioContext = class extends EventTarget {
      s = "running"; destination = new AudioDestinationNode(this);
      get state() { return this.s; }
      now(s) { this.s = s; this.hear({ type: "statechange" }); }
    };
    window.AudioContext = class extends BaseAudioContext {};
    window.OfflineAudioContext = class extends BaseAudioContext {};
    window.AudioNode = class extends EventTarget { constructor(c) { super(); this.c = c; } get context() { return this.c; } connect(to) { if (!to) throw new TypeError("no"); return to; } };
    window.AudioDestinationNode = class extends AudioNode {};
  `, ctx);
  vm.runInContext(src, ctx);
  let at = 0;
  const names = new Set();
  return {
    all, names,
    run: (js) => vm.runInContext(js, ctx),
    heard() { const m = all.slice(at).map((s) => { const [, name, what] = /^wlsoundk1(\w+):(.)$/.exec(s); names.add(name); return what; }); at = all.length; return m.join(""); },
  };
}

test("what can be heard and what can't", () => {
  const p = page();
  assert.strictEqual(p.heard(), "-", "it is there, and nothing plays");
  p.run("var v = new HTMLMediaElement({ muted: true }).autoplay()");
  assert.strictEqual(p.heard(), "S", "muted by the page");
  p.run("v.set({ muted: false })");
  assert.strictEqual(p.heard(), "L");
  p.run("v.set({ volume: 0 })");
  assert.strictEqual(p.heard(), "S");
  p.run("v.set({ volume: 1 }); v.fire('playing'); v.fire('volumechange')");
  assert.strictEqual(p.heard(), "L", "said once");
  p.run("v.pause()");
  assert.strictEqual(p.heard(), "-");
  p.run("v.is({ readyState: 1 }); v.autoplay()");
  assert.strictEqual(p.heard(), "?", "still loading: not known");
  p.run("v.is({ readyState: 4 }); v.fire('playing')");
  assert.strictEqual(p.heard(), "L");
  p.run("v.is({ ended: true }); v.fire('ended')");
  assert.strictEqual(p.heard(), "-");
  assert.strictEqual(p.names.size, 1, "one name for the page");
});

test("a video without sound can't be heard: the engine knows", () => {
  const p = page();
  p.run("var v = new HTMLMediaElement({ tracks: 0 }).autoplay()");
  assert.strictEqual(p.heard(), "-?");
  p.run("v.set({ muted: true })");
  assert.strictEqual(p.heard(), "S");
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
  assert.strictEqual(p.heard(), "-L");
  assert.strictEqual(p.run("r === a.promise && r.started === a && r.args.join() === '1,2'"), true, "the page's own promise");
  p.run("a.pause()");
  assert.strictEqual(p.heard(), "-");
  p.run("a.broken = new RangeError('no')");
  assert.strictEqual(p.run("try { a.play(); 'nothing' } catch (e) { e === a.broken }"), true);
  assert.strictEqual(p.heard(), "");
});

test("WebAudio: only what is on and leads somewhere", () => {
  const p = page();
  p.run("var v = new HTMLMediaElement({ muted: true }).autoplay()");
  assert.strictEqual(p.heard(), "-S");
  p.run("var c = new AudioContext(), n = new AudioNode(c), m = new AudioNode(c), off = new OfflineAudioContext(); n.connect(m); new AudioNode(off).connect(off.destination)");
  assert.strictEqual(p.heard(), "", "nothing leads to the speakers");
  assert.strictEqual(p.run("m.connect(c.destination) === c.destination"), true, "it gives what it gave");
  assert.strictEqual(p.heard(), "?");
  p.run("c.now('suspended')");
  assert.strictEqual(p.heard(), "S");
  p.run("c.now('running')");
  assert.strictEqual(p.heard(), "?");
  p.run("c.now('closed')");
  assert.strictEqual(p.heard(), "S");
  assert.strictEqual(p.run("try { n.connect() } catch (e) { e instanceof TypeError }"), true, "and its errors");
});

test("calls: it can't be told", () => {
  const p = page();
  p.run("new HTMLMediaElement({ muted: true, srcObject: {} }).autoplay()");
  assert.strictEqual(p.heard(), "-?");
});

test("a page that goes says so, and speaks up again if it was kept", () => {
  const p = page(), go = (type) => p.run(`listeners.${type}.forEach(f => f({ isTrusted: true }))`);
  p.run("var v = new HTMLMediaElement().autoplay()");
  go("pageshow");
  assert.strictEqual(p.heard(), "-L");
  p.run("listeners.pagehide.forEach(f => f({ isTrusted: false }))");
  assert.strictEqual(p.heard(), "", "one the page made up");
  go("pagehide");
  assert.strictEqual(p.heard(), "x");
  p.run("v.pause(); v.autoplay()");
  assert.strictEqual(p.heard(), "", "not while it is away");
  go("pageshow");
  assert.strictEqual(p.heard(), "L");
});

test("a page can't hide its sound, make some up, or get at the key", () => {
  const p = page();
  p.run(`var stolen = [], real = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "muted").get;
    var v = new HTMLMediaElement(), w = new HTMLMediaElement({ muted: true }), x = new HTMLMediaElement();
    for (const [k, to] of Object.entries({ muted: true, paused: true, ended: true, volume: 0, readyState: 0, audioTracks: [], srcObject: null })) Object.defineProperty(HTMLMediaElement.prototype, k, { get() { return to; }, set() {} });
    Object.defineProperty(AudioTrackList.prototype, "length", { get() { return 0; } });
    Object.defineProperty(Event.prototype, "target", { get() { return null; } });
    for (const C of [Set, WeakSet]) for (const k of ["add", "has", "delete", "forEach"]) if (C.prototype[k]) C.prototype[k] = function (...a) { stolen.push(a); };
    Array.prototype.forEach = Reflect.apply = Function.prototype.call = Function.prototype.apply = Function.prototype.bind = function (...a) { stolen.push(a); };
    EventTarget.prototype.addEventListener = (...a) => { stolen.push(a); };
    Object.prototype.get = Object.prototype.apply = (...a) => { stolen.push(a); };
    window.webkit.messageHandlers.ipc.postMessage = (m) => stolen.push(m);`);
  p.run("w.is({ paused: false }); for (const t of ['play', 'playing']) { const e = new Event(t, w); for (const f of listeners[t]) f(e); }");
  assert.strictEqual(p.heard(), "-S", "the real one is muted");
  p.run("v.play()");
  assert.strictEqual(p.heard(), "L", "and this one isn't");
  p.run("v.is({ paused: true }); w.is({ paused: true }); { const e = new Event('pause', v); for (const f of listeners.pause) f(e); }");
  assert.strictEqual(p.heard(), "-");
  p.run(`for (const [k, to] of Object.entries({ muted: false, paused: false, ended: false, volume: 1, readyState: 4 })) Object.defineProperty(x, k, { get: () => to });
    for (const e of [new Event("play", x), new Event("play", { paused: false }), new Event("play", null)]) for (const f of listeners.play) f(e);`);
  assert.strictEqual(p.heard(), "", "nothing plays");
  assert.strictEqual(p.run("stolen.length"), 0);
});

test("without WolfLite's channel it does nothing", () => {
  const ctx = vm.createContext({});
  vm.runInContext("var window = globalThis; window.HTMLMediaElement = class { play() {} }; var before = HTMLMediaElement.prototype.play;", ctx);
  vm.runInContext(src, ctx);
  assert.strictEqual(vm.runInContext("HTMLMediaElement.prototype.play === before", ctx), true);
});
