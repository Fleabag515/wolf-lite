// Linux: sets right what WebKitGTK says about sound (sound.rs). It takes media that the page
// muted for playing, and is one change behind when the volume changes. Each page and each frame
// says how it is with its own media, after a name of its own:
//   L: something can be heard   S: all that plays is silent   ?: it can't be told   -: nothing plays
//   x: it is gone
// It speaks up at the start too, so that sound.rs knows it from those of a window opened later.
// Where in doubt it isn't S: a speaker too many is better than one that is missing.
//
// The page must not be able to say so itself, or to hide its sound. The key stays in here, and
// everything used was taken before the page's own scripts ran, so that it doesn't help to
// replace it. (Not in here: anything that looks a method up later, such as on.add or forEach.)
(function () {
  var KEY = "/*KEY*/", wk = window.webkit && window.webkit.messageHandlers, to = wk && wk.ipc;
  if (!to || !window.HTMLMediaElement) return;
  var send = to.postMessage.bind(to), run = Reflect.apply, ME = Math.random().toString(36).slice(2, 12) + ":", last = "", away = false;
  function getter(of, name) { return Object.getOwnPropertyDescriptor(of.prototype, name).get; }
  var M = HTMLMediaElement, paused = getter(M, "paused"), ended = getter(M, "ended"), muted = getter(M, "muted"), volume = getter(M, "volume"),
      ready = getter(M, "readyState"), stream = getter(M, "srcObject"), tracks = getter(M, "audioTracks"), count = getter(AudioTrackList, "length");
  var target = getter(Event, "target"), listen = EventTarget.prototype.addEventListener;
  var add = Set.prototype.add, each = Set.prototype.forEach, drop = Set.prototype.delete, has = WeakSet.prototype.has, note = WeakSet.prototype.add;
  var on = new Set(), known = new WeakSet(), audio = new Set(), any, loud, doubt;

  function tell(s) { if (!away && s !== last) send("wlsound" + KEY + ME + (last = s)); }
  function media(el) {
    if (run(paused, el, []) || run(ended, el, [])) return run(drop, on, [el]);
    any = true;
    if (run(stream, el, [])) return doubt = true;   // a camera or a call: its sound is often somewhere else
    if (run(muted, el, []) || run(volume, el, []) === 0) return;
    if (run(ready, el, []) > 2 && run(count, run(tracks, el, []), []) > 0) loud = true;
    else doubt = true;                              // still loading, or a video without sound
  }
  function player(c) {
    var s = run(state, c, []);
    if (s === "running") doubt = true;
    if (s === "closed") run(drop, audio, [c]);
  }
  function look() {
    any = loud = doubt = false;
    run(each, on, [media]);
    run(each, audio, [player]);
    tell(loud ? "L" : doubt ? "?" : any ? "S" : "-");
  }

  var EVENTS = ["play", "playing", "pause", "ended", "emptied", "volumechange", "waiting"];
  // (also on the element itself: one that is not in the page is heard of nowhere else)
  function seen(el) {
    try { run(paused, el, []); } catch (x) { return; }   // (something else)
    if (!run(has, known, [el])) {
      run(note, known, [el]);
      for (var i = 0; i < EVENTS.length; i++) run(listen, el, [EVENTS[i], function () { run(add, on, [el]); look(); }]);
    }
    run(add, on, [el]);
    look();
  }
  for (var i = 0; i < EVENTS.length; i++) window.addEventListener(EVENTS[i], function (e) { seen(run(target, e, [])); }, true);
  M.prototype.play = new Proxy(M.prototype.play, {
    __proto__: null,
    apply: function (play, el, args) { var r = run(play, el, args); seen(el); return r; },
  });

  // WebAudio counts from when something is connected to the way out.
  if (window.AudioNode) {
    var state = getter(BaseAudioContext, "state"), of = getter(AudioNode, "context"), Out = AudioDestinationNode, Offline = OfflineAudioContext, is = Function.prototype[Symbol.hasInstance];
    AudioNode.prototype.connect = new Proxy(AudioNode.prototype.connect, {
      __proto__: null,
      apply: function (connect, node, args) {
        var r = run(connect, node, args), c = run(is, Out, [args[0]]) && run(of, args[0], []);
        if (c && !run(is, Offline, [c])) {
          run(add, audio, [c]);
          run(listen, c, ["statechange", look]);
          look();
        }
        return r;
      },
    });
  }

  window.addEventListener("pagehide", function (e) { if (e.isTrusted) { tell("x"); away = true; } }, true);
  window.addEventListener("pageshow", function (e) { if (e.isTrusted) { away = false; look(); } }, true);   // (also back to a page that was kept)
  look();
})();
