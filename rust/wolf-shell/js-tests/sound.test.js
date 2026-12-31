// Runs the REAL assets/sound.js and sound-page.js on a fake page. (In the engine they are in script
// worlds of their own, which share the elements and events; that is tested in smoke-scheme.py.) Run with:  node --test rust/wolf-shell/js-tests
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const read = (name) => fs.readFileSync(path.join(__dirname, "..", "assets", name), "utf8").replace("/*KEY*/", "k1");
const src = read("sound.js"), helper = read("sound-page.js");

// `heard()` gives what the script said since it was last asked, without the "NAME:".
function page(scripts = [src, helper]) {
  const all = [];
  const ctx = vm.createContext({ all });
  vm.runInContext(`
    var window = globalThis, listeners = {};
    window.webkit = { messageHandlers: { wlsound: { postMessage(m) { all.push(m); } } } };
    window.addEventListener = (type, f) => { const l = listeners[type] ??= []; if (!l.includes(f)) l.push(f); };
    window.EventTarget = class { on = {}; addEventListener(type, f) { (this.on[type] ??= []).push(f); } hear(e) { (this.on[e.type] ?? []).forEach(f => f(e)); } dispatchEvent(e) { for (const f of listeners[e.type] ?? []) if (!e.stopped) f(e); } };
    window.Event = class { constructor(type, target) { this.type = type; this._ = target; } get target() { return this._; } stopImmediatePropagation() { this.stopped = true; } };
    window.SubmitEvent = class extends Event { constructor(type, { submitter }) { if (!(submitter instanceof HTMLElement)) throw new TypeError("no"); super(type); this.submitter = submitter; } };
    window.Node = class extends EventTarget {
      kids = []; parent = null;
      appendChild(n) { this.kids.push(n); n.parent = this; return n; }
      getRootNode() { return this.parent ? this.parent.getRootNode() : this; }
      querySelectorAll(what) { return this.kids.flatMap(k => [k, ...k.querySelectorAll("*")]).filter(k => what === "*" || what.split(", ").includes(k.localName)); }
    };
    window.Element = class extends Node {
      #name; constructor(name) { super(); this.#name = name; } get localName() { return this.#name; }
      remove() { this.parent.kids.splice(this.parent.kids.indexOf(this), 1); this.parent = null; }
      attachShadow({ mode }) { const r = new ShadowRoot(); r.host = this; if (mode === "open") this.shadowRoot = r; return r; }
    };
    window.HTMLElement = class extends Element {};
    window.ShadowRoot = class extends Node {};
    window.Document = class extends Node { createElement(name) { return name === "audio" || name === "video" ? new HTMLMediaElement({ attached: false }, name) : new HTMLElement(name); } createElementNS(ns, name) { return this.createElement(name); } };
    window.document = new Document();
    window.AudioTrackList = class { constructor(n) { this.n = n; } get length() { return this.n; } };
    // One in the page is heard of by the window first (capture), one that isn't only by itself.
    window.HTMLMediaElement = class extends HTMLElement {
      #s;
      constructor(more = {}, name = "video") { super(name); this.#s = { paused: true, ended: false, muted: false, volume: 1, readyState: 4, srcObject: null, tracks: 1, attached: true, ...more }; }
      get paused() { return this.#s.paused; }  get ended() { return this.#s.ended; }  get muted() { return this.#s.muted; }  get volume() { return this.#s.volume; }
      get readyState() { return this.#s.readyState; }  get srcObject() { return this.#s.srcObject; }  get audioTracks() { return new AudioTrackList(this.#s.tracks); }
      is(more) { Object.assign(this.#s, more); }
      fire(type) { const e = new Event(type, this); if (this.#s.attached) (listeners[type] ?? []).forEach(f => f(e)); this.hear(e); const r = this.getRootNode(); if (r instanceof ShadowRoot) r.hear(e); }
      play(...args) { if (this.broken) throw this.broken; this.is({ paused: false }); return this.promise ??= { started: this, args }; }
      pause() { this.is({ paused: true }); this.fire("pause"); }
      set(more) { this.is(more); this.fire("volumechange"); }
      autoplay() { this.is({ paused: false }); this.fire("play"); this.fire("playing"); return this; }
    };
    window.Audio = function () { return document.createElement("audio"); };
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
  for (const s of scripts) vm.runInContext(s, ctx);
  let at = 0;
  const names = new Set();
  return {
    all, names,
    run: (js) => vm.runInContext(js, ctx),
    heard() { const m = all.slice(at).map((s) => { const [, name, what] = /^(\w+):(.)$/.exec(s); names.add(name); return what; }); at = all.length; return m.join(""); },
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

test("media that isn't in the page and starts by itself", () => {
  for (const make of ["new Audio()", "document.createElement('audio')", "document.createElementNS('x', 'video')"]) {
    const p = page();
    p.run("new HTMLMediaElement({ muted: true }).autoplay()");
    assert.strictEqual(p.heard(), "-S");
    p.run(`var a = ${make}; a.autoplay()`);
    assert.strictEqual(p.heard(), "L", make);
  }
  const p = page();
  assert.strictEqual(p.run("var P = Audio; class Mine extends Audio {}; new Mine() instanceof HTMLMediaElement && document.createElement('b').localName === 'b'"), true);
});

test("media in shadow roots, closed ones too", () => {
  for (const mode of ["open", "closed"]) {
    const p = page();
    p.run(`new HTMLMediaElement({ muted: true }).autoplay();
      var host = document.appendChild(new HTMLElement("div")), root = host.attachShadow({ mode: "${mode}" }), a = root.appendChild(new HTMLMediaElement({ attached: false }))`);
    assert.strictEqual(p.run("root instanceof ShadowRoot && root.host === host && root.kids.length === 1"), true, "nothing is left in it");
    p.heard();
    p.run("a.autoplay()");
    assert.strictEqual(p.heard(), "L", mode);
    p.run("a.pause()");
    assert.strictEqual(p.heard(), "S");
  }
});

test("shadow roots that came with the HTML are looked for before it says that all is silent", () => {
  const p = page();
  p.run(`var outer = document.appendChild(new HTMLElement("div")); outer.shadowRoot = new ShadowRoot();
    var inner = outer.shadowRoot.appendChild(new HTMLElement("p")); inner.shadowRoot = new ShadowRoot();
    var a = inner.shadowRoot.appendChild(new HTMLMediaElement({ attached: false })); a.autoplay()`);
  assert.strictEqual(p.heard(), "-", "(the engine knows)");
  p.run("new HTMLMediaElement({ muted: true }).autoplay()");
  assert.strictEqual(p.heard(), "L");
  p.run("a.pause()");
  assert.strictEqual(p.heard(), "S");
  p.run("a.autoplay()");
  assert.strictEqual(p.heard(), "L", "from now on it hears of it");
});

test("the same window again: document.open(), or a frame's first address", () => {
  const p = page();
  p.run("new HTMLMediaElement({ muted: true }).autoplay()");
  assert.strictEqual(p.heard(), "-S");
  p.run("listeners = {}");
  p.run(src);
  assert.strictEqual(p.heard(), "S", "it says it again");
  p.run("new HTMLMediaElement().autoplay()");
  assert.strictEqual(p.heard(), "L", "and hears again, once");
  assert.strictEqual(p.names.size, 1, "by the same name");
});

test("what the page replaces later doesn't change what sound-page.js tells", () => {
  const p = page([helper]);
  p.run(`var got = [], stolen = [], other = new HTMLMediaElement(), el = new HTMLMediaElement({ attached: false }), c = new AudioContext(), n = new AudioNode(c), host = new HTMLElement("div"), a;
    for (const t of ["k1", "k1on", "k1off"]) window.addEventListener(t, (e) => got[got.length] = t === "k1" ? e.submitter : t);
    const trap = function (...a) { stolen[stolen.length] = a; };
    for (const k of ["add", "has", "delete", "forEach"]) Set.prototype[k] = trap;
    Reflect.apply = Reflect.construct = Function.prototype.call = Function.prototype.apply = Function.prototype.bind = trap;
    EventTarget.prototype.dispatchEvent = EventTarget.prototype.addEventListener = trap;
    Element.prototype.remove = Node.prototype.appendChild = trap;
    Object.defineProperty(Element.prototype, "localName", { get: trap });
    Object.prototype.apply = Object.prototype.construct = trap;
    window.SubmitEvent = window.Event = trap;`);
  p.run("el.play(); a = document.createElement('audio'); host.attachShadow({ mode: 'closed' }); n.connect(c.destination)");
  assert.strictEqual(p.run("got.length === 4 && got[0] === el && got[1] === a && got[2] instanceof HTMLElement && got[3] === 'k1on'"), true);
  assert.strictEqual(p.run("stolen.length"), 0);
});

test("without WolfLite's channel it does nothing", () => {
  const ctx = vm.createContext({});
  vm.runInContext("var window = globalThis; window.HTMLMediaElement = class { play() {} }; var before = HTMLMediaElement.prototype.play;", ctx);
  vm.runInContext(src, ctx);
  assert.strictEqual(vm.runInContext("HTMLMediaElement.prototype.play === before", ctx), true);
});
