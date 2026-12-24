// WolfLite shell — in-page defense + navigation plumbing + SponsorBlock.
// Injected into every page the content webview loads. Honest scope: the
// shell filters at the app layer (fetch/XHR/element src) and hides via
// engine-computed selectors; network-layer blocking is etp_engine's job in
// the real product.
(function () {
  var P = window.WL_PORT;
  // Linux/WebKit refuses http://127.0.0.1 calls from https pages (mixed content), so
  // there the shell sets WL_IPC and requests go over wry's message channel instead.
  // The Rust side only forwards the few page-facing endpoints.
  var IPC = !!(window.WL_IPC && window.ipc), pending = {}, seq = 0;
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
        window.ipc.postMessage(JSON.stringify({ i: i, p: p }));
        setTimeout(function () { if (pending[i]) { delete pending[i]; resolve(null); } }, 15000);
      });
    }
    return fetch("http://127.0.0.1:" + P + p).then(function (r) { return r.json(); }).catch(function () { return null; });
  }
  // Shared with WolfLite's other page scripts (youtube.js), which run after this one;
  // on Linux they must use the same reply channel. It only reaches the page-facing API.
  try { Object.defineProperty(window, "__wlApi", { value: api }); } catch (e) {}

  function start() {
    var patterns = [], selectors = [];
    var blocked = function (u) {
      try {
        var url = new URL(u, location.href);
        // the shell's own calls and first-party requests are never filtered by substring rules
        if (url.hostname === "127.0.0.1" && url.port === String(P)) return false;
        var host = url.hostname.toLowerCase().replace(/\.+$/, ""); // "tracker.test." == "tracker.test"
        var firstParty = url.origin === location.origin;
        return patterns.some(function (p) {
          if (p.t === "h") return host === p.v || host.endsWith("." + p.v);
          return !firstParty && url.href.includes(p.v);
        });
      } catch (e) { return false; }
    };
    // Proxies of the real functions, which read as native code: sites such as YouTube
    // look at whether fetch has been replaced.
    var X = XMLHttpRequest.prototype, stopped = new WeakSet();
    if (typeof window.fetch === "function") {
      window.fetch = new Proxy(window.fetch, { apply: function (t, self, a) {
        var i = a[0], u = typeof i === "string" ? i : (i && (i.url || i.href)) || "";
        if (blocked(u)) return Promise.reject(new Error("wl-blocked"));
        return Reflect.apply(t, self, a);
      } });
    }
    X.open = new Proxy(X.open, { apply: function (t, self, a) {
      if (blocked(String(a[1]))) stopped.add(self); else stopped.delete(self);
      return Reflect.apply(t, self, a);
    } });
    X.send = new Proxy(X.send, { apply: function (t, self, a) {
      if (stopped.has(self)) throw new Error("wl-blocked");
      return Reflect.apply(t, self, a);
    } });
    var scrub = function (root) {
      if (!root || !root.querySelectorAll) return;
      root.querySelectorAll("img[src],script[src],iframe[src],source[src],video[src],audio[src],link[href]").forEach(function (el) {
        var a = el.tagName === "LINK" ? "href" : "src";
        var v = el.getAttribute && el.getAttribute(a);
        if (v && blocked(v)) el.remove();
      });
    };
    var applyCss = function () {
      var st = document.getElementById("wl-css");
      if (!st) {
        st = document.createElement("style");
        st.id = "wl-css";
        (document.head || document.documentElement).appendChild(st);
      }
      st.textContent = selectors.join("\n");
    };
    var loadDefense = function () {
      return api("/api/page-defense?url=" + encodeURIComponent(location.href)).then(function (d) {
        if (d) { patterns = d.patterns || []; selectors = d.selectors || []; applyCss(); scrub(document); }
      });
    };

    // --- SponsorBlock: poll playback time, ask the server for decisions ---
    // The same report tells the start page what you watched and how far you got.
    var sbVideo = null, sbMuted = false;
    // The video in YouTube's small player. The page's address says nothing about it, so the
    // tab is told, for the address bar and to come back to it.
    var small = "", reportTitle = function () {};
    setInterval(function () {
      if (!/(^|\.)youtube\.com$|(^|\.)youtu\.be$/.test(location.hostname)) return;
      var m = location.search.match(/[?&]v=([\w-]{6,})/) || location.pathname.match(/\/(?:shorts|embed)\/([\w-]{6,})/);
      var vid = (m || [])[1];
      // The main player (never the hover preview). In the pop-out player the page
      // address has no ?v=, so the player says what is playing.
      var p = document.getElementById("movie_player");
      var vd = p && p.getVideoData ? p.getVideoData() : null;
      var now = !vid && vd && vd.video_id && document.querySelector("ytd-app[miniplayer-is-active]") ? vd.video_id : "";
      if (now !== small) { small = now; reportTitle(); }
      vid = vid || small;
      if (!vid) return;
      var mine = vd && vd.video_id === vid;
      var v = (mine && p.querySelector && p.querySelector("video")) || document.querySelector("video.html5-main-video") || document.querySelector("video");
      if (!v) return;
      if (vid !== sbVideo) { sbVideo = vid; }
      var q = "/api/sb/decision?video=" + vid + "&t=" + v.currentTime + "&tab_id=" + window.WL_TAB_ID + "&tok=" + encodeURIComponent(window.WL_TOKEN || "");
      if (mine && vd.title && !v.paused) q += "&d=" + (v.duration || 0) + "&title=" + encodeURIComponent(vd.title) + "&ch=" + encodeURIComponent(vd.author || "");
      api(q).then(function (d) {
        if (!d) return;
        if (d.action === "skip" && d.jump_to) v.currentTime = d.jump_to + 0.05;
        else if (d.action === "mute") { if (!v.muted) { v.muted = true; sbMuted = true; } }
        // only undo a mute WE applied: never override the viewer's own mute
        else if (d.action === "none" && sbMuted) { v.muted = false; sbMuted = false; }
      });
    }, 300);

    // (navigation, back/forward/reload are sent natively by the shell: nothing to poll here)

    var armed = false;
    var arm = function () {
      if (armed) return;
      armed = true;
      loadDefense();
      // Report the document title so the tab strip stays current. This script also
      // runs inside the page's frames (WebView2 injects it into every frame), and a
      // frame's title is not the tab's: YouTube's sign-in frames made the tab title
      // flip back and forth.
      var topFrame = false;
      try { topFrame = window.top === window; } catch (e) {}
      reportTitle = function () {
        if (topFrame && window.WL_TAB_ID && document.title) {
          api("/api/report-title?tab_id=" + window.WL_TAB_ID + "&tok=" + encodeURIComponent(window.WL_TOKEN || "") +
              "&title=" + encodeURIComponent(document.title) + (location.hostname === "www.youtube.com" ? "&playing=" + small : ""));
        }
      };
      reportTitle();
      setInterval(reportTitle, 1500);
      setInterval(function () { if (patterns.length) scrub(document); }, 1500);
    };
    if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", arm);
    else arm();
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
