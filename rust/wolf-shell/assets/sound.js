// Linux: sets right what WebKitGTK says about sound (sound.rs). It takes media that the page
// muted for playing, and is one change behind when the volume changes. Each page and each frame
// says how it is with its own media, after a name of its own:
//   L: something can be heard   S: all that plays is silent   ?: it can't be told   -: nothing plays
//   x: it is gone
// It speaks up at the start too, so that sound.rs knows it from those of a window opened later.
// Where in doubt it isn't S: a speaker too many is better than one that is missing.
//
// This runs in a script world of its own: it sees the page's elements, but the page's scripts
// can't reach it, its way to sound.rs or the functions it uses, not even through a frame. What
// only they know of (media outside the page, shadow roots, WebAudio) comes from sound-page.js.
(function () {
  var KEY = "/*KEY*/", to = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.wlsound;
  if (!to) return;
  // (document.open(), or a frame's first address: it is the window that was there)
  if (window.wlSound) return window.wlSound();
  var ME = Math.random().toString(36).slice(2, 12) + ":", last = "", away = false, audio = 0;
  var on = new Set(), known = new WeakSet();
  var EVENTS = ["play", "playing", "pause", "ended", "emptied", "volumechange", "waiting"];

  function tell(s) { if (!away && s !== last) to.postMessage(ME + (last = s)); }
  function now() {
    var any = false, loud = false, doubt = audio > 0;
    on.forEach(function (el) {
      if (el.paused || el.ended) return on.delete(el);
      any = true;
      if (el.srcObject) return doubt = true;   // a camera or a call: its sound is often somewhere else
      if (el.muted || el.volume === 0) return;
      if (el.readyState > 2 && el.audioTracks.length > 0) loud = true;
      else doubt = true;                       // still loading, or a video without sound
    });
    return loud ? "L" : doubt ? "?" : any ? "S" : "-";
  }
  function look() {
    var s = now();
    // (before it says that all is silent, it makes sure that there is nothing else)
    if (s === "S" && last !== "S") { search(document); s = now(); }
    tell(s);
  }

  function note(el) {
    if (!(el instanceof HTMLMediaElement) && !("paused" in el && "audioTracks" in el)) return;   // (the second: one of a frame)
    // (also on the element itself: one that is not in the page is heard of nowhere else)
    if (!known.has(el)) {
      known.add(el);
      EVENTS.forEach(function (t) { el.addEventListener(t, heard); });
    }
    on.add(el);
  }
  function heard(e) { note(e.target); look(); }
  // Media events don't leave a shadow root.
  function root(r) {
    if (known.has(r)) return;
    known.add(r);
    ["play", "playing"].forEach(function (t) { r.addEventListener(t, heard, true); });
    r.querySelectorAll("audio, video").forEach(note);
  }
  // (those that came with the page's HTML: sound-page.js doesn't hear of them)
  function search(place) {
    place.querySelectorAll("*").forEach(function (el) {
      if (el.shadowRoot) { root(el.shadowRoot); search(el.shadowRoot); }
    });
  }

  // From sound-page.js: an element that may play one day, or one in a new shadow root.
  function told(e) {
    e.stopImmediatePropagation();
    var el = e.submitter, r = el && el.getRootNode();
    if (r instanceof ShadowRoot) root(r);
    if (el) { note(el); look(); }
  }
  function webAudio(e) { e.stopImmediatePropagation(); audio += e.type === KEY + "on" ? 1 : -1; look(); }
  function later() { if (last === "S") { search(document); look(); } }
  function leave(e) { if (e.isTrusted) { tell("x"); away = true; } }
  function back(e) { if (e.isTrusted) { away = false; look(); } }   // (also back to a page that was kept)
  // (document.open() took all listeners away; adding one that is there does nothing)
  (window.wlSound = function () {
    last = "";
    away = false;
    EVENTS.forEach(function (t) { window.addEventListener(t, heard, true); });
    window.addEventListener(KEY, told, true);
    window.addEventListener(KEY + "on", webAudio, true);
    window.addEventListener(KEY + "off", webAudio, true);
    window.addEventListener("DOMContentLoaded", later, true);
    window.addEventListener("load", later, true);
    window.addEventListener("pagehide", leave, true);
    window.addEventListener("pageshow", back, true);
    look();
  })();
})();
