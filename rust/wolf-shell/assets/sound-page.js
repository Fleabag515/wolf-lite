// Linux: tells sound.js, which the page can't reach, of what only the page's own scripts know:
// media that isn't in the page, new shadow roots, and whether WebAudio is on.
// A page that gets at KEY can only point at elements, which sound.js looks at itself, or say
// something about its own WebAudio. Everything used was taken before the page's scripts ran, so
// that it doesn't help to replace it later. (So nothing here looks a method up when it is used.)
(function () {
  var KEY = "/*KEY*/", run = Reflect.apply, make = Reflect.construct, page = window, doc = document;
  if (!window.HTMLMediaElement || !window.SubmitEvent) return;
  function getter(of, name) { return Object.getOwnPropertyDescriptor(of.prototype, name).get; }
  var Plain = Event, Pointing = SubmitEvent, send = EventTarget.prototype.dispatchEvent, listen = EventTarget.prototype.addEventListener;
  var create = Document.prototype.createElement, append = Node.prototype.appendChild, remove = Element.prototype.remove, named = getter(Element, "localName");
  // (an event is what both worlds see; `submitter` is the one way in it for an element of a closed root)
  function point(el) { try { run(send, page, [new Pointing(KEY, { __proto__: null, submitter: el })]); } catch (x) {} }
  // `then` gets what the function gave. Its result and its errors stay as they are.
  function after(of, name, then) {
    of[name] = new Proxy(of[name], {
      __proto__: null,
      apply: function (f, self, args) { var r = run(f, self, args); then(r, self, args); return r; },
    });
  }
  function made(el) { var n = run(named, el, []); if (n === "audio" || n === "video") point(el); }
  after(Document.prototype, "createElement", made);
  after(Document.prototype, "createElementNS", made);
  after(HTMLMediaElement.prototype, "play", function (r, el) { point(el); });
  after(Element.prototype, "attachShadow", function (root) {
    var i = run(create, doc, ["i"]);
    run(append, root, [i]);
    point(i);
    run(remove, i, []);
  });
  window.Audio = new Proxy(Audio, {
    __proto__: null,
    construct: function (C, args, as) { var el = make(C, args, as); point(el); return el; },
  });

  // WebAudio counts from when something is connected to the way out.
  if (!window.AudioNode) return;
  var add = Set.prototype.add, each = Set.prototype.forEach, drop = Set.prototype.delete;
  var state = getter(BaseAudioContext, "state"), of = getter(AudioNode, "context"), Out = AudioDestinationNode, Offline = OfflineAudioContext, is = Function.prototype[Symbol.hasInstance];
  var all = new Set(), any = false, was = false;
  function player(c) {
    var s = run(state, c, []);
    if (s === "running") any = true;
    if (s === "closed") run(drop, all, [c]);
  }
  function look() {
    any = false;
    run(each, all, [player]);
    if (any !== was) run(send, page, [new Plain(KEY + ((was = any) ? "on" : "off"))]);
  }
  after(AudioNode.prototype, "connect", function (r, node, args) {
    var c = run(is, Out, [args[0]]) && run(of, args[0], []);
    if (!c || run(is, Offline, [c])) return;
    run(add, all, [c]);
    run(listen, c, ["statechange", look]);
    look();
  });
})();
