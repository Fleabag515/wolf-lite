// LiteWolf's script for every page: how its page scripts reach LiteWolf, SponsorBlock on
// YouTube, and the holes that blocked ads leave elsewhere. (The blocking itself is the web
// engine's: rust/wl-demo/src/blocking.rs.)
(function () {
  var P = window.WL_PORT;
  // Linux/WebKit refuses http://127.0.0.1 calls from https pages (mixed content), so
  // there the shell sets WL_IPC and requests go over wry's message channel instead.
  // The Rust side only forwards the few page-facing endpoints.
  var IPC = !!(window.WL_IPC && window.ipc), pending = {}, seq = 0;
  // Each message begins with the tab's token: LiteWolf doesn't look at any other.
  var TOKEN = window.WL_TOKEN || "";
  window.__wlReply = function (i, text) {
    var cb = pending[i];
    delete pending[i];
    if (cb) { try { cb(JSON.parse(text)); } catch (e) { cb(null); } }
  };
  function api(p) {
    if (IPC) {
      return new Promise(function (resolve) {
        var i = ++seq;
        pending[i] = resolve;
        window.ipc.postMessage(TOKEN + JSON.stringify({ i: i, p: p }));
        setTimeout(function () { if (pending[i]) { delete pending[i]; resolve(null); } }, 15000);
      });
    }
    return fetch("http://127.0.0.1:" + P + p).then(function (r) { return r.json(); }).catch(function () { return null; });
  }
  // Shared with LiteWolf's other page scripts (youtube.js), which run after this one;
  // on Linux they must use the same reply channel. It only reaches the page-facing API.
  try { Object.defineProperty(window, "__wlApi", { value: api }); } catch (e) {}

  var YOUTUBE = /(^|\.)youtube\.com$|(^|\.)youtu\.be$/;
  if (!YOUTUBE.test(location.hostname)) return hideHoles();

  // The boxes that blocked ads would have filled, but not where you turned blocking off.
  function hideHoles() {
    var OFF = [/*OFF*/];   // those sites, put in by the shell (a page can't see them here)
    var above = location.ancestorOrigins, site = above && above.length ? above[above.length - 1].replace(/^\w+:\/\//, "") : location.hostname;
    if (OFF.some(function (s) { return site === s || site.endsWith("." + s); })) return;
    try {
      var sheet = new CSSStyleSheet();
      sheet.replaceSync('ins.adsbygoogle, [id^="google_ads_iframe"], [id^="div-gpt-ad"], [data-google-query-id], [id^="taboola-"], .OUTBRAIN, amp-ad { display: none !important; }');
      document.adoptedStyleSheets = [].slice.call(document.adoptedStyleSheets).concat(sheet);
    } catch (e) {}
  }

  // --- SponsorBlock: tell the server where the video is, and do what it says ---
  // The same report tells the start page what you watched and how far you got.
  var top = false;
  try { top = window.top === window; } catch (e) {}
  var last = null, muted = false, at = 0, asked = 0, quiet = 0, unknown = 0;
  // The video in YouTube's small player. The page's address says nothing about it, so the
  // tab is told, for the address bar and to come back to it.
  var small = null;
  function tellSmall() {
    if (top && window.WL_TAB_ID) {
      api("/api/report-title?tab_id=" + window.WL_TAB_ID + "&tok=" + encodeURIComponent(window.WL_TOKEN || "") +
          "&title=" + encodeURIComponent(document.title) + "&playing=" + small);
    }
  }
  setInterval(function () {
    var m = location.search.match(/[?&]v=([\w-]{6,})/) || location.pathname.match(/\/(?:shorts|embed)\/([\w-]{6,})/);
    var vid = (m || [])[1];
    // The main player (never the hover preview). In the pop-out player the page
    // address has no ?v=, so the player says what is playing.
    var p = document.getElementById("movie_player");
    var vd = p && p.getVideoData ? p.getVideoData() : null;
    var inSmall = !vid && vd && vd.video_id && document.querySelector("ytd-app[miniplayer-is-active]") ? vd.video_id : "";
    if (inSmall !== small) {
      small = inSmall;
      tellSmall();
      if (small) setTimeout(tellSmall, 1500);   // the page has the video's title by then
    }
    vid = vid || small;
    if (!vid) return;
    var mine = vd && vd.video_id === vid;
    var v = (mine && p.querySelector && p.querySelector("video")) || document.querySelector("video.html5-main-video") || document.querySelector("video");
    if (!v) return;
    // Nothing to skip for a while: no need to ask before that, unless you jump elsewhere.
    var now = Date.now(), moved = v.currentTime - at;
    if (vid === last && now < quiet && moved > -0.5 && moved < (now - asked) / 1000 * (v.playbackRate || 1) + 1) return;
    if (vid !== last) unknown = 0;
    last = vid;
    at = v.currentTime;
    asked = now;
    quiet = 0;
    var q = "/api/sb/decision?video=" + vid + "&t=" + v.currentTime + "&tab_id=" + window.WL_TAB_ID + "&tok=" + encodeURIComponent(window.WL_TOKEN || "");
    if (mine && vd.title && !v.paused) q += "&d=" + (v.duration || 0) + "&title=" + encodeURIComponent(vd.title) + "&ch=" + encodeURIComponent(vd.author || "");
    api(q).then(function (d) {
      if (!d) return;
      if (d.action === "skip" && d.jump_to) v.currentTime = d.jump_to + 0.05;
      else if (d.action === "mute") { if (!v.muted) { v.muted = true; muted = true; } }
      else if (d.action === "none") {
        // only undo a mute WE applied: never override the viewer's own mute
        if (muted) { v.muted = false; muted = false; }
        // (A reason: it isn't known yet. If that stays so for 3 s, nobody has marked anything.)
        if (!d.reason || ++unknown > 10) quiet = asked + Math.min(2000, (d.next_skip_in == null ? 60 : d.next_skip_in) * 1000 / (v.playbackRate || 1) - 600);
      }
    });
  }, 300);
})();
