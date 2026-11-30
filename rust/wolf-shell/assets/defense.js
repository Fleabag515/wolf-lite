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

  function start() {
    var patterns = [], selectors = [];
    var blocked = function (u) {
      try {
        var url = new URL(u, location.href);
        return patterns.some(function (p) {
          if (p.t === "h") return url.hostname === p.v || url.hostname.endsWith("." + p.v);
          return url.href.includes(p.v);
        });
      } catch (e) { return false; }
    };
    var of_ = window.fetch;
    window.fetch = function (i, init) {
      var u = typeof i === "string" ? i : (i && i.url) || "";
      if (blocked(u)) return Promise.reject(new Error("wl-blocked"));
      return of_.apply(this, arguments);
    };
    var oo = XMLHttpRequest.prototype.open;
    XMLHttpRequest.prototype.open = function (m, u) { this.__wl = blocked(u); return oo.apply(this, arguments); };
    var os_ = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.send = function () {
      if (this.__wl) throw new Error("wl-blocked");
      return os_.apply(this, arguments);
    };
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
    var sbVideo = null;
    setInterval(function () {
      if (!/(^|\.)youtube\.com$|(^|\.)youtu\.be$/.test(location.hostname)) return;
      var m = location.search.match(/[?&]v=([\w-]{6,})/) || location.pathname.match(/\/(?:shorts|embed)\/([\w-]{6,})/);
      var vid = (m || [])[1];
      if (!vid) return;
      var v = document.querySelector("video.html5-main-video") || document.querySelector("video");
      if (!v) return;
      if (vid !== sbVideo) { sbVideo = vid; }
      api("/api/sb/decision?video=" + vid + "&t=" + v.currentTime).then(function (d) {
        if (!d) return;
        if (d.action === "skip" && d.jump_to) v.currentTime = d.jump_to + 0.05;
        else if (d.action === "mute") v.muted = true;
        else if (d.action === "none" && v.muted) v.muted = false;
      });
    }, 300);

    // --- navigation plumbing: chrome bar -> server -> this webview ---
    // (the shell navigates natively over IPC mode, so the long-poll is not needed there)
    if (!IPC) (function navLoop() {
      api("/api/next-nav").then(function (r) {
        if (!r) return setTimeout(navLoop, 300);
        if (r.url) location.href = r.url;
        else if (r.action === "back") { history.back(); setTimeout(navLoop, 300); }
        else if (r.action === "fwd") { history.forward(); setTimeout(navLoop, 300); }
        else if (r.action === "reload") location.reload();
        else setTimeout(navLoop, 250);
      });
    })();

    var armed = false;
    var arm = function () {
      if (armed) return;
      armed = true;
      loadDefense();
      // report the document title so the tab strip stays current
      var reportTitle = function () {
        if (window.WL_TAB_ID && document.title) {
          api("/api/report-title?tab_id=" + window.WL_TAB_ID +
              "&title=" + encodeURIComponent(document.title));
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
