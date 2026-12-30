// Linux: sets right what WebKitGTK says about sound (sound.rs). It takes media that the page
// muted for playing, and is one change behind when the volume changes.
//   N: another page   L: something can be heard   S: all that plays is silent   ?: not known
//   F: from a frame, where something can be heard
// Where in doubt it isn't S: a speaker too many is better than one that is missing.
(function () {
  var KEY = "/*KEY*/", wk = window.webkit && window.webkit.messageHandlers, to = wk && wk.ipc;
  if (!to || !window.HTMLMediaElement) return;
  var send = to.postMessage.bind(to), page = window.top === window, on = new Set(), known = new WeakSet(), other = false, last = "";
  function tell(s) { if (s !== last) send("wlsound" + KEY + (last = s)); }
  function look() {
    var any = false, loud = false, hushed = true;
    on.forEach(function (el) {
      if (el.paused || el.ended) return on.delete(el);
      any = true;
      if (el.srcObject) other = true;   // a camera or a call: its sound is often somewhere else
      if (el.muted || el.volume === 0) return;
      hushed = false;
      if (el.readyState > 2) loud = true;
    });
    if (page) tell(loud ? "L" : any && hushed && !other ? "S" : "?");
    else if (loud || other) tell("F");
  }
  var EVENTS = ["play", "playing", "pause", "ended", "emptied", "volumechange", "waiting"];
  // (also on the element itself: one that is not in the page is heard of nowhere else)
  function seen(el) {
    if (!known.has(el)) {
      known.add(el);
      EVENTS.forEach(function (t) { el.addEventListener(t, function () { on.add(el); look(); }); });
    }
    on.add(el);
    look();
  }
  EVENTS.forEach(function (t) {
    window.addEventListener(t, function (e) { if (e.target instanceof HTMLMediaElement) seen(e.target); }, true);
  });
  HTMLMediaElement.prototype.play = new Proxy(HTMLMediaElement.prototype.play, {
    apply: function (play, el, args) { var r = Reflect.apply(play, el, args); seen(el); return r; },
  });
  ["AudioContext", "webkitAudioContext"].forEach(function (n) {
    if (window[n]) window[n] = new Proxy(window[n], { construct: function (C, args, as) { other = true; look(); return Reflect.construct(C, args, as); } });
  });
  function start() { last = ""; if (page) tell("N"); look(); }
  window.addEventListener("pageshow", function (e) { if (e.persisted) start(); });   // back to a page that was kept
  start();
})();
