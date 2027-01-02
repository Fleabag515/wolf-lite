// LiteWolf for YouTube: ad removal, a fixed home layout, clutter hiding,
// click-to-pop-out and a natural volume curve on YouTube Music.
// Ported from the YTM-Volume extension (hide.js, player.js, content.js). Injected
// into every page at document start, in the page's own JS world (YouTube's player
// API is reachable), and does nothing outside YouTube.
// Settings come from LiteWolf (Settings > YouTube); window.__wlYT(settings) applies
// a change live, so the app can push new settings into open tabs.
(function () {
  var host = location.hostname;
  if (!host) {
    // A blank frame a page makes (about:blank, srcdoc, blob:) has a fetch of its own
    // that the page's hooks don't cover, and YouTube uses such frames to get around
    // page scripts. Inside YouTube, video data fetched there is cleaned the same way.
    try {
      var up = window.parent !== window && !window.__wlYTFrame && window.parent.__wlYTFrame;
      if (up) { up(window); Object.defineProperty(window, "__wlYTFrame", { value: up }); }
    } catch (e) {}
    return;
  }
  if (host !== "www.youtube.com" && host !== "music.youtube.com") return;
  if (window.__wlYT) return;
  var api = window.__wlApi; // defense.js's local-server bridge (fetch, or IPC on Linux)

  var DEFAULTS = {
    layout: true, thumb_width: 320,
    hide_shorts: true, hide_playables: true, hide_topics: true, hide_posts: true, hide_mixes: true, hide_watch_later: false,
    click: "video", mini_controls: true, watch_later_panel: true, unmute_previews: true,
    music_volume_curve: true, block_ads: true,
  };
  var S = Object.assign({}, DEFAULTS);

  // ---- Ads. LiteWolf's own code; what YouTube does was learned with a test rig and
  // from uBlock Origin's public rules.
  // Video ads arrive as fields of a video's data: written into the first page
  // (ytInitialPlayerResponse), and fetched when you move between videos
  // (/youtubei/v1/player, or /youtubei/v1/get_watch, which streams).
  // 1. Taking the fields out is not enough any more. YouTube's servers know an ad was
  //    due and hold the video back for the ad's length (a black, buffering player),
  //    and an ad nobody watched is due again on the next video. So the request for
  //    the data says no ads are wanted: a flag in its "params". The reply then has no
  //    ad fields, and the video starts at once. See FLAGS.
  // 2. Ad fields that come anyway (the first page's data, or a flag YouTube stopped
  //    honoring) are still removed, from those replies only and on the way in: the
  //    keys are renamed in the text as it streams past, so nothing is buffered and
  //    nothing is sent again.
  // 3. YouTube tests for ad blockers: it parses made-up replies with "adPlacements"
  //    and the other fields in them (through JSON.parse and Response.json) and looks
  //    whether they are still there. It also fetches one with a request that claims
  //    to be for /youtubei/v1/player but is answered from a data: address. A blocker
  //    that edits everything the page parses, or believes the request, fails, and is
  //    answered with "Ad blockers are not allowed". So JSON.parse and Response.json
  //    are never touched, and a reply is picked by the address it really came from.
  //    The hooks are proxies of the real functions, which read as native code.
  // Hooks are installed at document start and check the switch at use time.
  // On www.youtube.com adBreakHeartbeatParams stays (uBlock Origin leaves it too);
  // YouTube Music loses it as well.
  var WWW = host === "www.youtube.com";
  var AD_KEYS = ["adPlacements", "adSlots", "playerAds"].concat(WWW ? [] : ["adBreakHeartbeatParams"]);
  // The "Ad blockers are not allowed" message can come with a video's data too, and so
  // can an order to start without sound (see FLAGS).
  var MUTE = "muteOnStart", KEYS = AD_KEYS.concat("enforcementMessageViewModel", MUTE);
  // Each key is renamed to random letters of the same length (new on every page), so
  // a reply keeps its size.
  var RENAMED = {}, KEY_RE = new RegExp('"(' + KEYS.join("|") + ')"', "g"), LONGEST = 0;
  KEYS.forEach(function (k) {
    for (var r = ""; r.length < k.length;) r += String.fromCharCode(97 + Math.floor(Math.random() * 26));
    RENAMED[k] = r;
    LONGEST = Math.max(LONGEST, k.length + 2);
  });
  // The order to start without sound is only taken out for the video you open (`opened`):
  // hover previews and the ads among the videos start that way on purpose.
  function rename(text, opened) {
    return text.replace(KEY_RE, function (m, k) { return k === MUTE && !opened ? m : '"' + RENAMED[k] + '"'; });
  }
  // Text arrives in pieces, and a key can be cut in two: how much of this piece is whole.
  function wholeUpTo(text) {
    var i = text.lastIndexOf('"');
    if (i < 0 || text.length - i >= LONGEST) return text.length;
    var tail = text.slice(i);
    return KEYS.some(function (k) { return ('"' + k + '"').indexOf(tail) === 0; }) ? i : text.length;
  }
  // The same for data that is already an object: the first page's, or an XHR read as JSON.
  function strip(t) {
    if (!t || typeof t !== "object") return;
    AD_KEYS.forEach(function (k) { if (k in t) delete t[k]; });
    var m = t.auxiliaryUi && t.auxiliaryUi.messageRenderers;
    if (m && m.enforcementMessageViewModel) delete m.enforcementMessageViewModel;
    var sound = asked && t.videoDetails && t.videoDetails.videoId === asked && t.playerConfig && t.playerConfig.audioConfig;
    if (sound) delete sound[MUTE];
  }
  function pruneAds(o) {
    if (!S.block_ads || !o || typeof o !== "object") return o;
    if (Array.isArray(o)) {
      for (var i = 0; i < o.length && i < 4; i++) if (o[i]) strip(o[i].playerResponse);
    } else {
      strip(o);
      strip(o.playerResponse);
    }
    return o;
  }
  // What YouTube's own ad_status.js sets. LiteWolf blocks doubleclick.net, where that
  // file comes from, and a page that can't load it is taken for an ad blocker.
  if (WWW) window.google_ad_status = 1;

  // The "no ads" flags, in the order they are tried: protobuf bytes (base64) added to
  // the request's params. YouTube closes such doors now and then. It refuses the request
  // (it answers UNPLAYABLE, "This content isn't available"), or it ignores the flag and
  // sends the ads anyway, and the video starts 10 to 20 seconds late. Both are noticed:
  // the same video is asked for again with the next flag, and what works is kept for the
  // rest of the page. With none left, ads are still removed (2. above), but videos start
  // late.
  // The first asks the way a channel's page does for the video it plays by itself. That
  // one starts without sound, so the data says so too, and that is taken out (MUTE).
  // The second gave the data of a normal request minus the ads, until YouTube began to
  // ignore it for every video in December 2026.
  var FLAGS = ["eAFgAQ", "oAEBogYBLg"];
  var at = 0;        // the flag in use; FLAGS.length = none
  var back = -1;     // while a refusal is being checked: the flag to return to if the video itself is the problem
  var asked = "";    // the video last asked for
  var refused = "";  // the last video whose refusal was checked, so it isn't checked twice
  function flagged(params) {
    try {
      var raw = params ? atob(decodeURIComponent(params).replace(/-/g, "+").replace(/_/g, "/")) : "", flag = atob(FLAGS[at]);
      if (raw.slice(-flag.length) === flag) return params; // already there
      return btoa(raw + flag).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
    } catch (e) { return params; }
  }
  // YouTube builds each request as an object and turns it into text (JSON.stringify):
  // the flag goes into a watch page's requests for a video's data there. A get_watch
  // request carries the player's request inside, next to the one for the related list.
  function ask(o) {
    if (!S.block_ads || !WWW || at >= FLAGS.length || !o || typeof o !== "object") return o;
    var c = o.context && o.context.client, both = !!(o.playerRequest && o.watchNextRequest), req = both ? o.playerRequest : o;
    // Only the player's own request says how the video will be played (contentPlaybackContext).
    // The related list's request has a videoId too, and its params mean something else.
    var plays = req.playbackContext && req.playbackContext.contentPlaybackContext;
    if (!c || c.clientName !== "WEB" || !req.videoId || !plays) return o;
    if (/^YAHIAQ/.test(req.params || "")) { // a hover preview: those have no ads
      if (asked === req.videoId) asked = ""; // the next data for this video is the preview's
      return o;
    }
    asked = req.videoId;
    // copies: YouTube's own objects are left as they are
    var mine = Object.assign({}, req, { params: flagged(req.params) });
    return both ? Object.assign({}, o, { playerRequest: mine }) : mine;
  }
  // The player loads a video again, once it has it: that asks for the video's data
  // again, with whatever flag is in use. It keeps its place in the video and in a playlist.
  function again(id, start) {
    var tries = 0, timer = setInterval(function () {
      var p = document.getElementById("movie_player"), r = p && p.getPlayerResponse && p.getPlayerResponse();
      var here = r && r.videoDetails && r.videoDetails.videoId === id && p.loadVideoById;
      if (here) {
        var t = Math.max(start || 0, (p.getCurrentTime && p.getCurrentTime()) || 0);
        if (t > 0.5 && !r.videoDetails.isLive) p.loadVideoById(id, t); else p.loadVideoById(id);
      }
      if (here || ++tries > 300) clearInterval(timer);
    }, 50);
  }
  // A video's data came in, saying whether it can be played: "OK", "UNPLAYABLE", ...
  // (id: the video, when the reply names it early enough)
  function replied(status, id) {
    if (id !== asked && (id || status !== "OK")) return; // some other video's: a preview, say
    if (status === "OK") { back = -1; return; } // if a flag was in doubt, the one in use now works
    var checking = back >= 0;
    if (status !== "UNPLAYABLE" && status !== "ERROR") { if (checking) { at = back; back = -1; } return; }
    if (!checking && (at >= FLAGS.length || !asked || asked === refused)) return;
    if (!checking) { back = at; refused = asked; }
    if (at >= FLAGS.length) { at = back; back = -1; return; } // refused with no flag too: it's the video, not the flag
    at++;
    again(asked);
  }
  // The video can be played, but its data came with ads all the same.
  function adsCame(id) {
    if (id !== asked || back >= 0 || at + 1 >= FLAGS.length) return;
    at++;
    again(id);
  }
  // The first page's data comes inside the page, where no flag can be put. Its ads are
  // removed, and the player is told to load the video again, which asks with the flag.
  try {
    var initialPlayer;
    Object.defineProperty(window, "ytInitialPlayerResponse", {
      configurable: true,
      get: function () { return initialPlayer; },
      set: function (v) {
        var had = S.block_ads && v && typeof v === "object" && AD_KEYS.some(function (k) { return k in v; });
        initialPlayer = pruneAds(v);
        if (!had || !WWW || at >= FLAGS.length) return;
        var id = v.videoDetails && v.videoDetails.videoId, start = v.playerConfig && v.playerConfig.playbackStartConfig;
        if (id) again(id, (start && start.startSeconds) || 0);
      },
    });
  } catch (e) {}
  // YouTube's own addresses that answer with a video's data.
  var AD_PATH = /^\/(?:youtubei\/v1\/(?:player|get_watch|navigation\/resolve_url)|watch|playlist)$/;
  function carriesAds(u) {
    try {
      var x = new URL(u, location.href);
      return x.origin === location.origin && AD_PATH.test(x.pathname);
    } catch (e) { return false; }
  }
  // The same reply with its ad keys renamed, still streaming. Only text is touched.
  // A video's own reply also says, near its start, whether the video can be played.
  var STATUS = /"playabilityStatus":\{"status":"(\w+)"/, VIDEO = /"videoDetails":\{"videoId":"([\w-]+)"/;
  var MAIN = /^\/youtubei\/v1\/(?:player|get_watch)$/, ADS = new RegExp('"(?:' + AD_KEYS.join("|") + ')"');
  function cleaned(win, res, urlOf) {
    try {
      if (!S.block_ads || !res || !res.body || res.status < 200 || res.status > 599) return res;
      // where it really came from, read with the browser's own getter (see 3.)
      var from = urlOf.call(res);
      if (!from || !carriesAds(from)) return res;
      if (!/json|text\//i.test(res.headers.get("content-type") || "")) return res;
      var where = new URL(from).pathname, main = MAIN.test(where), hold = "", head = main ? "" : null, status = "", video = "", ads = false;
      var look = function (end) {
        if (head === null) return;
        var m = !status && STATUS.exec(head), id = null;
        if (m) status = m[1];
        if (status) id = VIDEO.exec(head);
        if (!id && !end && head.length < 300000) return; // the video's name comes a little later
        video = id ? id[1] : "";
        if (status) replied(status, video);
        head = null;
      };
      var body = res.body.pipeThrough(new win.TextDecoderStream()).pipeThrough(new win.TransformStream({
        transform: function (chunk, c) {
          if (head !== null) { head += chunk; look(false); }
          // Is this the video you open? get_watch is only asked when you go to one. Its data can
          // name another video than the one asked for: a paid one comes with its trailer.
          var opened = main && (/get_watch$/.test(where) || (!!video && video === asked));
          if (main && !ads) ads = ADS.test(hold + chunk);
          var s = rename(hold + chunk, opened), i = wholeUpTo(s);
          hold = s.slice(i);
          if (i) c.enqueue(s.slice(0, i));
        },
        flush: function (c) {
          look(true);
          if (hold) c.enqueue(hold);
          if (ads && status === "OK") adsCame(video);
        },
      })).pipeThrough(new win.TextEncoderStream());
      var out = new win.Response(body, { status: res.status, statusText: res.statusText, headers: res.headers });
      ["url", "type", "redirected"].forEach(function (k) { Object.defineProperty(out, k, { value: k === "url" ? from : res[k] }); });
      return out;
    } catch (e) { return res; }
  }
  function hook(win) {
    try {
      var urlOf = win.Response && (Object.getOwnPropertyDescriptor(win.Response.prototype, "url") || {}).get;
      if (typeof win.fetch === "function" && urlOf) {
        win.fetch = new Proxy(win.fetch, { apply: function (t, self, a) {
          var p = Reflect.apply(t, self, a), u = a[0];
          u = typeof u === "string" ? u : (u && (u.url || u.href)) || ""; // a string, a Request or a URL
          return S.block_ads && carriesAds(String(u)) ? p.then(function (res) { return cleaned(win, res, urlOf); }) : p;
        } });
      }
      win.JSON.stringify = new Proxy(win.JSON.stringify, { apply: function (t, self, a) {
        try { a[0] = ask(a[0]); } catch (e) {}
        return Reflect.apply(t, self, a);
      } });
      var X = win.XMLHttpRequest && win.XMLHttpRequest.prototype, ours = new WeakSet(), last = new WeakMap();
      if (!X) return;
      X.open = new Proxy(X.open, { apply: function (t, self, a) {
        try { if (carriesAds(String(a[1]))) ours.add(self); else ours.delete(self); } catch (e) {}
        return Reflect.apply(t, self, a);
      } });
      ["response", "responseText"].forEach(function (name) {
        var d = Object.getOwnPropertyDescriptor(X, name);
        if (!d || !d.get) return;
        Object.defineProperty(X, name, { configurable: true, enumerable: d.enumerable, set: d.set, get: new Proxy(d.get, { apply: function (t, self, a) {
          var v = Reflect.apply(t, self, a);
          if (!S.block_ads || !ours.has(self)) return v;
          if (typeof v !== "string") return pruneAds(v);
          var was = last.get(self);
          if (!was || was[0] !== v) {
            var its = VIDEO.exec(v);
            last.set(self, was = [v, rename(v, !!its && its[1] === asked)]);
          }
          // still loading: a key cut in two waits for its other half
          return self.readyState === 4 ? was[1] : was[1].slice(0, wholeUpTo(was[1]));
        } }) });
      });
    } catch (e) {}
  }
  hook(window);
  try { Object.defineProperty(window, "__wlYTFrame", { value: hook }); } catch (e) {}
  // If an ad plays anyway (YouTube changes its formats often), jump to its end and
  // press Skip. The ad shares the <video> with the real video, so nothing else
  // about it (volume, speed) is touched.
  function skipAd() {
    if (!S.block_ads) return;
    var p = document.getElementById("movie_player");
    if (!p || !p.classList || !p.classList.contains("ad-showing")) return;
    var v = p.querySelector("video");
    if (v && isFinite(v.duration) && v.duration > 0 && v.currentTime < v.duration - 0.1) v.currentTime = v.duration;
    var b = p.querySelector(".ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern");
    if (b) b.click();
  }
  window.addEventListener("playing", skipAd, true);
  window.addEventListener("timeupdate", skipAd, true);
  // If YouTube shows its "Ad blockers are not allowed" message anyway, it's hidden at
  // once (AD_RULES), then closed the way its own X closes it, so the page scrolls
  // again. The video YouTube paused for it plays on; one you paused stays paused.
  var lastPlaying = 0;
  window.addEventListener("timeupdate", function (e) { if (e && e.target && !e.target.paused) lastPlaying = Date.now(); }, true);
  function closeNag() {
    if (!S.block_ads) return;
    var m = document.querySelector("ytd-enforcement-message-view-model");
    if (!m) return;
    var d = m.closest && m.closest("tp-yt-paper-dialog");
    if (d && typeof d.close === "function") d.close();
    m.remove();
    var p = document.getElementById("movie_player");
    var v = p && p.querySelector && p.querySelector("video");
    if (v && v.paused && Date.now() - lastPlaying < 3000) {
      var r = v.play();
      if (r && r.catch) r.catch(function () {});
    }
  }
  // An ad can also stall before it plays (no events), still showing its Skip button.
  setInterval(function () { skipAd(); closeNag(); }, 500);

  // Run fn(<html>) now, or as soon as the document element exists.
  function withRoot(fn) {
    if (document.documentElement) return fn(document.documentElement);
    var mo = new MutationObserver(function () {
      if (document.documentElement) { mo.disconnect(); fn(document.documentElement); }
    });
    mo.observe(document, { childList: true });
  }

  // ---- Volume curve (YouTube Music). The slider is linear, hearing is not: the
  // bottom half of the slider is where all the useful range is. Squaring the value
  // gives an even feel. Patched on the media element itself, so it holds however
  // YouTube Music sets the volume, and reads back the slider's own value.
  if (host === "music.youtube.com") {
    var vd = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "volume");
    if (vd && vd.get && vd.set) {
      Object.defineProperty(HTMLMediaElement.prototype, "volume", {
        configurable: true, enumerable: vd.enumerable,
        get: function () { var v = vd.get.call(this); return S.music_volume_curve ? Math.sqrt(v) : v; },
        set: function (v) {
          v = Number(v);
          if (S.music_volume_curve && v >= 0 && v <= 1) v = v * v;
          vd.set.call(this, v); // out-of-range values still throw, as they normally do
        },
      });
    }
  }

  // ---- Clutter hiding + fixed grid (from hide.js) ----
  var RULES = {
    shorts: [
      "ytd-reel-shelf-renderer", "ytd-rich-shelf-renderer[is-shorts]",
      "ytd-rich-section-renderer:has(ytd-rich-shelf-renderer[is-shorts])",
      "grid-shelf-view-model:has(ytm-shorts-lockup-view-model)", "ytm-shorts-lockup-view-model",
      "ytd-shelf-renderer:has(ytm-shorts-lockup-view-model)", "ytd-reel-item-renderer",
      'ytd-rich-item-renderer:has(a[href*="/shorts/"])', 'ytd-video-renderer:has(a[href*="/shorts/"])',
      'ytd-compact-video-renderer:has(a[href*="/shorts/"])', 'yt-lockup-view-model:has(a[href*="/shorts/"])',
      'ytd-grid-video-renderer:has(a[href*="/shorts/"])', 'ytd-guide-entry-renderer:has(a[title="Shorts"])',
      'ytd-mini-guide-entry-renderer[aria-label="Shorts"]',
      // sidebar entries by address (any UI language; the label moved onto the inner link in 2026)
      'ytd-guide-entry-renderer:has(a[href^="/shorts"])', 'ytd-mini-guide-entry-renderer:has(a[href^="/shorts"])'],
    playables: [
      "ytd-rich-shelf-renderer[is-playables]", 'ytd-rich-section-renderer:has(a[href^="/playables"])',
      'ytd-rich-item-renderer:has(a[href^="/playables"])', 'ytd-guide-entry-renderer:has(a[href^="/playables"])',
      'ytd-mini-guide-entry-renderer:has(a[href^="/playables"])'],
    topics: [
      "ytd-rich-section-renderer:has(ytd-chips-shelf-with-video-shelf-renderer)",
      "ytd-chips-shelf-with-video-shelf-renderer"],
    posts: [
      'ytd-rich-section-renderer:has(ytd-post-renderer, ytd-backstage-post-thread-renderer, a[href^="/post/"])',
      'ytd-rich-item-renderer:has(ytd-post-renderer, ytd-backstage-post-thread-renderer, a[href^="/post/"])'],
    watch_later: [
      'toggle-button-view-model:has(button[aria-label="Watch later"])',
      'ytd-thumbnail-overlay-toggle-button-renderer:has([aria-label="Watch later"])',
      ".ytp-watch-later-button", 'ytd-guide-entry-renderer:has(a[href="/playlist?list=WL"])'],
    mixes: [
      "ytd-radio-renderer", "ytd-compact-radio-renderer", 'ytd-rich-item-renderer:has(a[href*="start_radio=1"])',
      'yt-lockup-view-model:has(a[href*="start_radio=1"])', 'ytmusic-two-row-item-renderer:has(a[href*="list=RD"])'],
  };
  // Ad slots: sponsored cards in feeds and search, the home masthead, watch-page
  // sidebar and companion ads, product shelves, player overlays and Premium promos.
  // Not #player-ads itself: YouTube looks whether that box is hidden. What it holds is.
  var AD_RULES = [
    "ytd-ad-slot-renderer", "ytd-rich-item-renderer:has(ytd-ad-slot-renderer)",
    "ytd-rich-section-renderer:has(ytd-ad-slot-renderer)",
    // The same kinds of card outside such a slot (YouTube's own "Featured" promotions): no
    // video has an advertiser's line or button.
    "ytd-rich-item-renderer:has(feed-ad-metadata-view-model, ad-button-view-model, ad-button-group-view-model)",
    "ytd-rich-section-renderer:has(feed-ad-metadata-view-model, ad-button-view-model, ad-button-group-view-model)",
    "ytd-in-feed-ad-layout-renderer",
    "#masthead-ad", "ytd-banner-promo-renderer", "ytd-video-masthead-ad-v3-renderer", "ytd-statement-banner-renderer",
    "ytd-primetime-promo-renderer", "ytd-brand-video-singleton-renderer", "ytd-brand-video-shelf-renderer",
    "ytd-promoted-sparkles-web-renderer", "ytd-promoted-sparkles-text-search-renderer", "ytd-promoted-video-renderer",
    "ytd-display-ad-renderer", "ytd-search-pyv-renderer", "ytd-companion-slot-renderer",
    "ytd-player-legacy-desktop-watch-ads-renderer", "ytd-merch-shelf-renderer",
    'ytd-engagement-panel-section-list-renderer[target-id="engagement-panel-ads"]',
    ".ytp-ad-overlay-container", ".ytp-ad-image-overlay", ".ytp-featured-product", "ytd-mealbar-promo-renderer",
    "ytmusic-mealbar-promo-renderer", "ytmusic-statement-banner-renderer",
    // the "Ad blockers are not allowed" message and the shade behind it
    "tp-yt-paper-dialog:has(ytd-enforcement-message-view-model)",
    "body:has(ytd-enforcement-message-view-model) tp-yt-iron-overlay-backdrop"];
  var MINI_CONTROLS =
    ".ytp-player-minimized .ytp-chrome-bottom { display: block !important; z-index: 100 !important; }\n" +
    ".ytp-player-minimized:not(:hover) .ytp-chrome-bottom { opacity: 0 !important; }\n" +
    ".ytp-player-minimized:hover .ytp-chrome-bottom { opacity: 1 !important; }\n" +
    ".ytp-player-minimized :is(.ytp-fullscreen-button, .ytp-subtitles-button) { display: inline-block !important; }\n" +
    ".ytp-player-minimized .ytp-chrome-bottom .ytp-progress-bar-container { display: none !important; }\n" +
    // The slider goes above those buttons: they reach down over it and left one row of
    // pixels to grab. It gets a zone of 16 px for the mouse. YouTube's own zone comes and
    // goes, and grows over the buttons once the mouse is in it.
    ".ytp-player-minimized > .ytp-progress-bar-container { z-index: 101 !important; }\n" +
    ".ytp-player-minimized .ytp-progress-bar::before { content: ''; position: absolute; left: 0; right: 0; bottom: 0; height: 16px; }\n" +
    ".ytp-player-minimized .ytp-progress-bar-padding { height: 16px !important; }\n" +
    ".ytp-player-minimized .ytx-mini-button { display: none !important; }\n";

  // Linux (WebKitGTK): what makes scrolling smoother there. The bar at the top blurs what is
  // under it, 48 px wide, again in every frame: it is plain instead (it was 90 % opaque).
  // Nothing that contains or clips a card (content-visibility): a card's highlight reaches out
  // of it, and the card isn't ":hover" any more once its preview lies over it.
  var WEBKIT = WWW && !!window.WL_IPC;
  var LIGHTER =
    "#frosted-glass { backdrop-filter: none !important; background: var(--yt-sys-color-baseline--base-background, var(--yt-spec-base-background)) !important; }\n";

  var style = document.createElement("style");
  style.id = "wl-youtube";

  function apply(s) {
    S = Object.assign({}, DEFAULTS, s || {});
    withRoot(function (root) {
      root.toggleAttribute("data-ytx-unmute", !!S.unmute_previews);
      root.toggleAttribute("data-ytx-mini", S.click === "popout");
      root.toggleAttribute("data-ytx-controls", !!S.mini_controls);
      root.toggleAttribute("data-ytx-wlpanel", !!S.watch_later_panel);
      var css = S.block_ads ? AD_RULES.join(",\n") + " { display: none !important; }\n" : "";
      if (S.layout) {
        Object.keys(RULES).forEach(function (k) {
          // Shorts show where you asked for them (see askedForShorts).
          var where = k === "shorts" ? ":root:not([data-ytx-shorts]) " : "";
          if (S["hide_" + k]) css += RULES[k].map(function (r) { return where + r; }).join(",\n") + " { display: none !important; }\n";
        });
        // One continuous grid instead of YouTube's fixed rows; fitGrid() sets the count.
        css += "ytd-rich-grid-row, ytd-rich-grid-row > #contents { display: contents !important; }\n";
      }
      if (WEBKIT) css += LIGHTER;
      // While a click is being turned into a pop-out, hide the watch page / menu flashing by.
      css += "html[data-ytx-mini-pending] ytd-watch-flexy, html[data-ytx-queueing] ytd-popup-container { opacity: 0 !important; }\n";
      css += S.mini_controls ? MINI_CONTROLS : ".ytx-mini-button { display: none !important; }\n";
      style.textContent = css;
      if (!style.isConnected) root.appendChild(style);
      fitGrid();
    });
  }

  // Hidden Shorts come out when you choose the "Shorts" button above a search or the home
  // page, or a channel's Shorts tab, and go again when you choose something else.
  function askedForShorts() {
    if (/^\/(@[^/]+|(c|channel|user)\/[^/]+)\/shorts\/?$/.test(location.pathname)) return true;
    return [].some.call(document.querySelectorAll('yt-chip-cloud-chip-renderer, chip-view-model, [role="tab"]'), function (c) {
      if ((c.textContent || "").trim() !== "Shorts" || c.closest("yt-tab-group-shape")) return false;
      var on = c.matches('[selected], [aria-selected="true"]') || c.querySelector('[aria-selected="true"]');
      return !!on && c.getClientRects().length > 0;
    });
  }
  function noteShorts() {
    var root = document.documentElement;
    if (root) root.toggleAttribute("data-ytx-shorts", askedForShorts());
  }
  if (host === "www.youtube.com" && document.addEventListener) {
    // (the button is marked as chosen a moment after the click)
    var look = function () { [0, 150, 600, 1500, 3000].forEach(function (ms) { setTimeout(noteShorts, ms); }); };
    document.addEventListener("click", look, true);
    document.addEventListener("yt-navigate-finish", look);
    document.addEventListener("DOMContentLoaded", look);
  }

  // Auto-fit: every video is exactly thumb_width CSS px wide, as many fit per row as
  // the grid's width allows, and the rows are centered. Refits when the window or
  // sidebar changes size, so it follows any screen size or resolution.
  var GAP = 16; // YouTube's --ytd-rich-grid-item-margin
  var ITEMS = ["", " > ytd-rich-grid-row > #contents"].map(function (row) {
    return "ytd-rich-grid-renderer > #contents" + row + " > ytd-rich-item-renderer:not([is-slim-media]):not([is-post])";
  }).join(",\n");
  var gridStyle = document.createElement("style");
  gridStyle.id = "wl-youtube-grid";
  var observed = null;
  var ro = typeof ResizeObserver === "function" ? new ResizeObserver(function () { fitGrid(); }) : null;
  function thumbOf(t) { return Math.min(480, Math.max(120, t | 0 || 320)); }
  function perRow(width, thumb) {
    return Math.max(1, Math.floor((width + 0.5) / (thumbOf(thumb) + GAP)));
  }
  // YouTube keeps full-size titles and avatars however narrow a card is, so below
  // 240 px a title shrinks to a few letters. Shrink each card's contents with it
  // instead, down to 65% so text stays readable. The card itself keeps its width.
  var CARD_PARTS = ITEMS.split(",\n").map(function (s) { return s + " > *"; }).join(",\n");
  function textScale(thumb) { return Math.max(0.65, Math.min(1, thumbOf(thumb) / 240)); }
  function fitGrid() {
    if (host !== "www.youtube.com" || !document.querySelectorAll) return false;
    if (!S.layout) { gridStyle.textContent = ""; return true; }
    // The outer grid is as wide as the page gives it; only its #contents is resized
    // below, so measuring the outer one can't feed back into itself.
    var grid = [].slice.call(document.querySelectorAll("ytd-rich-grid-renderer")).find(function (g) { return g.clientWidth > 0; });
    if (!grid) return false; // not on a grid page, or not laid out yet
    var cs = typeof getComputedStyle === "function" ? getComputedStyle(grid) : {};
    var width = grid.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0);
    var t = thumbOf(S.thumb_width), n = perRow(width, t), z = textScale(t);
    var css =
      "ytd-rich-grid-renderer { --ytd-rich-grid-items-per-row: " + n + " !important; }\n" +
      "ytd-rich-grid-renderer > #contents { box-sizing: border-box !important; width: " + n * (t + GAP) + "px !important;" +
      " max-width: none !important; margin-left: auto !important; margin-right: auto !important; }\n" +
      ITEMS + " { max-width: " + t + "px !important; margin-left: " + GAP / 2 + "px !important; margin-right: " + GAP / 2 + "px !important; }\n" +
      (z < 1 ? CARD_PARTS + " { zoom: " + z.toFixed(3) + " !important; }\n" : "");
    if (gridStyle.textContent !== css) gridStyle.textContent = css;
    if (!gridStyle.isConnected) document.documentElement.appendChild(gridStyle);
    if (ro && observed !== grid) { if (observed) ro.unobserve(observed); observed = grid; ro.observe(grid); }
    return true;
  }
  // After a navigation the grid can take a moment to appear: try a few times.
  function scheduleFit(tries) {
    if (fitGrid() || tries <= 0) return;
    setTimeout(function () { scheduleFit(tries - 1); }, 250);
  }
  window.__wlYTPerRow = perRow; // for tests
  if (host === "www.youtube.com") {
    document.addEventListener("yt-navigate-finish", function () { scheduleFit(20); });
    window.addEventListener("resize", function () { fitGrid(); });
  }
  Object.defineProperty(window, "__wlYT", { value: apply });
  apply(DEFAULTS);
  if (api) api("/api/youtube").then(function (s) { if (s && !s.error) apply(s); });

  if (host !== "www.youtube.com") return;

  // ---- Player features (from player.js) ----
  var on = function (name) { return document.documentElement.hasAttribute("data-ytx-" + name); };
  var miniActive = function () { return !!document.querySelector("ytd-app[miniplayer-is-active]"); };
  var player = function () { return document.getElementById("movie_player"); };
  // Same as pressing "i": watch page -> miniplayer (back to the previous page), or miniplayer -> watch page.
  var toggleMini = function () {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "i", code: "KeyI", keyCode: 73, which: 73, bubbles: true }));
  };

  // Hover previews: unmute, unless the main/mini player is already playing.
  // YouTube re-mutes ~100 ms after start, so unmute again once. Never loop.
  // Only when the mouse is over the preview: in-feed ads autoplay in the same
  // player with no hover, and must stay muted.
  var pointer = null;
  window.addEventListener("pointermove", function (e) { pointer = { x: e.clientX, y: e.clientY }; }, { capture: true, passive: true });
  var underPointer = function (el) {
    if (!pointer || !el.getBoundingClientRect) return false;
    var r = el.getBoundingClientRect();
    return pointer.x >= r.left && pointer.x <= r.right && pointer.y >= r.top && pointer.y <= r.bottom;
  };
  window.addEventListener("playing", function (e) {
    var video = e.target, preview = video.closest && video.closest("#inline-preview-player");
    if (!preview || !on("unmute") || !underPointer(preview)) return;
    var unmute = function () {
      // (1: playing, 3: about to)
      var p = player(), state = p && p.getPlayerState && p.getPlayerState();
      if (state === 1 || state === 3) return;
      if (preview.unMute) preview.unMute();
      video.muted = false;
    };
    unmute();
    setTimeout(unmute, 300);
  }, true);
  // And the other way round: a preview that is still there when the video you chose starts
  // goes quiet, or you'd hear both.
  window.addEventListener("playing", function (e) {
    if (!on("unmute") || !(e.target.closest && e.target.closest("#movie_player"))) return;
    var preview = document.getElementById("inline-preview-player");
    if (preview && preview.mute) preview.mute();
  }, true);

  // Hover previews grow a little over their card once the video runs, as YouTube's own did
  // (now they have the size of the thumbnail). Only a transform: nothing in the page moves.
  // YouTube ends a preview when the mouse leaves its box, and that grows with it.
  var GROW = 1.25, grown = null; // {box, obs} while one is large
  var growStyle = document.createElement("style");
  growStyle.textContent =
    // (above the cards and what lies on them, below YouTube's top bar: that has 2018 and more)
    "[data-ytx-grown] { transform: scale(" + GROW + "); transform-origin: var(--ytx-x) var(--ytx-y); transition: transform 150ms ease-out; z-index: 1000; }\n" +
    "[data-ytx-grown] .ytdVideoPreviewMediaContainer { border-radius: 12px; box-shadow: 0 4px 24px rgba(0,0,0,.45); }\n" +
    "@media (prefers-reduced-motion: reduce) { [data-ytx-grown] { transition: none; } }\n";
  withRoot(function (r) { r.append(growStyle); });
  // The card under the preview, where the mouse is.
  function cardUnder(box) {
    return document.elementsFromPoint(pointer.x, pointer.y).filter(function (e) { return !box.contains(e); })
      .map(function (e) { return e.closest(CARDS + ", yt-lockup-view-model, ytd-compact-video-renderer, " + NOT_GROWN); }).find(Boolean);
  }
  var NOT_GROWN = "ytd-ad-slot-renderer, ytd-in-feed-ad-layout-renderer, ytd-reel-shelf-renderer, ytd-rich-shelf-renderer[is-shorts], ytm-shorts-lockup-view-model, ytd-reel-item-renderer";
  // From where the box has to grow to stay in the page's part of the window; null if it can't.
  function growFrom(r) {
    var page = document.getElementById("page-manager"), p = page && page.getBoundingClientRect(), top = 0;
    ["masthead-container", "frosted-glass"].forEach(function (id) {
      var bar = document.getElementById(id);
      if (bar) top = Math.max(top, bar.getBoundingClientRect().bottom);
    });
    function from(start, size, min, max) {
      if (size * GROW > max - min) return null;
      var to = Math.max(min, Math.min(start - size * (GROW - 1) / 2, max - size * GROW));
      return (start - to) / (GROW - 1);
    }
    var x = from(r.left, r.width, p && p.width ? Math.max(0, p.left) : 0, root().clientWidth), y = from(r.top, r.height, top, innerHeight);
    return x === null || y === null ? null : { x: x, y: y };
  }
  function shrink() {
    if (!grown) return;
    grown.obs.disconnect();
    grown.box.removeAttribute("data-ytx-grown");
    grown = null;
  }
  function grow(preview) {
    var box = preview.closest("[data-ytd-video-preview-hit-box]");
    if (!box || grown || !underPointer(preview)) return;
    var r = box.getBoundingClientRect(), card = cardUnder(box), at = growFrom(r);
    if (!at || r.height > r.width || !card || card.closest(NOT_GROWN)) return;
    box.style.setProperty("--ytx-x", at.x + "px");
    box.style.setProperty("--ytx-y", at.y + "px");
    box.setAttribute("data-ytx-grown", "");
    // YouTube has one box for all previews: it is small again before it goes to the next card.
    var plays = function () { return !!box.querySelector(".ytdVideoPreviewPlaying"); }, played = plays();
    var obs = new MutationObserver(function () {
      if (played && !plays() || !box.getClientRects().length) return shrink();
      played = plays();
    });
    obs.observe(box, { attributes: true, attributeFilter: ["class"], subtree: true });
    grown = { box: box, obs: obs };
  }
  window.addEventListener("playing", function (e) {
    var preview = e.target.closest && e.target.closest("#inline-preview-player");
    if (preview) grow(preview);
  }, true);
  // The mouse may come only after the video started (it was on the title), or leave while
  // YouTube lets the preview go on (to the title again).
  window.addEventListener("pointerover", function (e) {
    var box = e.target.closest && e.target.closest("[data-ytd-video-preview-hit-box]");
    if (!box) return shrink();
    var preview = box.querySelector("#inline-preview-player"), video = preview && preview.querySelector("video");
    if (video && !video.paused && video.currentTime > 0) grow(preview);
  }, { capture: true, passive: true });
  window.addEventListener("resize", shrink);

  // Pop-out mode: the first click on a video opens it in YouTube's miniplayer in place,
  // using the card's own "More actions > Add to queue" (no page load, scroll kept).
  // Once the miniplayer is open YouTube plays clicked videos inside it.
  // Fallback if that menu item isn't found: load the watch page, then press "i".
  var CARDS = "ytd-rich-item-renderer, ytd-video-renderer, ytd-grid-video-renderer";
  var sleep = function (ms) { return new Promise(function (r) { setTimeout(r, ms); }); };
  function waitFor(fn, ms) {
    return (async function () {
      for (var t = 0; t < ms; t += 50) {
        var v = fn();
        if (v) return v;
        await sleep(50);
      }
    })();
  }

  function cardOf(id) {
    return id && document.querySelector(":is(" + CARDS + '):has(a[href*="v=' + CSS.escape(id) + '"])');
  }
  function menuOf(card) {
    return card && card.querySelector('button[aria-label="More actions"], button[aria-label="Action menu"]');
  }

  var root = function () { return document.documentElement; };
  var pending = false, bypass = false, restoreY = null;
  function startPending() {
    pending = true;
    restoreY = scrollY;
    root().setAttribute("data-ytx-mini-pending", "");
    setTimeout(clearPending, 4000);
  }
  function clearPending() {
    pending = false;
    root().removeAttribute("data-ytx-mini-pending");
  }

  // Chooses "Add to queue" in a card's menu. False if it isn't there: it goes by the English
  // label.
  async function addToQueue(menuButton) {
    menuButton.click();
    var item = await waitFor(function () {
      return [].slice.call(document.querySelectorAll("ytd-popup-container yt-list-item-view-model, ytd-popup-container ytd-menu-service-item-renderer"))
        .find(function (e) { return e.offsetParent && /Add to queue/i.test(e.textContent); });
    }, 2000);
    if (item) (item.querySelector("[role=menuitem], button, a") || item).click();
    else document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", keyCode: 27, bubbles: true }));
    return !!item;
  }
  async function queueInMini(menuButton, id, link, resumeAt) {
    root().setAttribute("data-ytx-queueing", "");
    try {
      if (!await addToQueue(menuButton)) {
        bypass = true;
        link.click();
        return;
      }
      var p = await waitFor(function () { var q = player(); return q && q.getVideoData && q.getVideoData().video_id === id && q; }, 5000);
      if (p && resumeAt) p.seekTo(resumeAt, true);
      if (p) p.playVideo();
    } finally {
      root().removeAttribute("data-ytx-queueing");
    }
  }

  // Fullscreen from the miniplayer: YouTube ignores fullscreen while minimized, so expand
  // to the watch page, use YouTube's own fullscreen, and drop back when fullscreen ends.
  var fsFromMini = false;
  function fullscreenFromMini() {
    fsFromMini = true;
    restoreY = scrollY;
    toggleMini();
    setTimeout(function () { if (!document.fullscreenElement) fsFromMini = false; }, 6000);
  }
  document.addEventListener("fullscreenchange", function () {
    if (!document.fullscreenElement && fsFromMini) { fsFromMini = false; toggleMini(); }
  });

  // The miniplayer's queue keeps playing suggestions even with autoplay off.
  // After a video ends there, pause whatever starts next unless you clicked something.
  var blockNextUntil = 0;
  window.addEventListener("ended", function (e) {
    if (!(e.target.closest && e.target.closest(".ytp-player-minimized"))) return;
    var p = player(), toggle = p && p.querySelector(".ytp-autonav-toggle-button");
    var autoplayOn = !!toggle && toggle.getAttribute("aria-checked") === "true";
    var mini = document.querySelector("ytd-miniplayer");
    var m = mini ? mini.innerText.match(/Queue\D*(\d+)\s*\/\s*(\d+)/) : null; // "Queue • 2 / 2"
    var moreQueued = m && Number(m[1]) < Number(m[2]);
    if (!autoplayOn && !moreQueued) blockNextUntil = Date.now() + 8000;
  }, true);
  window.addEventListener("playing", function (e) {
    if (Date.now() < blockNextUntil && e.target.closest && e.target.closest("#movie_player")) player().pauseVideo();
  }, true);

  // Capture on window: YouTube stops some clicks before they reach document.
  window.addEventListener("click", function (e) {
    blockNextUntil = 0; // any click means you're choosing what plays
    var t = e.target;
    if (t.closest && t.closest(".ytx-queue-button")) {
      e.stopImmediatePropagation();
      e.preventDefault();
      return queuePreview();
    }
    if (t.closest && t.closest(".ytp-player-minimized .ytp-fullscreen-button")) {
      e.stopImmediatePropagation();
      e.preventDefault();
      return fullscreenFromMini();
    }
    if (t.closest && t.closest(".ytx-mini-button")) return toggleMini();

    if (!on("mini") || e.button || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
    if (location.pathname === "/watch" || miniActive()) return;
    var link = t.closest && t.closest('a[href*="/watch?"]');
    if (!link) return;
    if (bypass) { bypass = false; return startPending(); }
    var id = new URL(link.href).searchParams.get("v");
    // A hover preview floats outside its card, so find the card by video id.
    var menu = menuOf(link.closest(CARDS) || cardOf(id));
    if (!id || !menu) return startPending();
    e.preventDefault();
    e.stopImmediatePropagation();
    // Pick up where the hover preview was, and stop it so it doesn't hold the miniplayer back.
    var preview = document.getElementById("inline-preview-player");
    var resumeAt = preview && preview.getVideoData && preview.getVideoData().video_id === id ? preview.getCurrentTime() : 0;
    if (preview && preview.pauseVideo) preview.pauseVideo();
    queueInMini(menu, id, link, resumeAt);
  }, true);

  // Small DOM helpers. Built by hand: YouTube's Trusted Types block innerHTML.
  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text) e.textContent = text;
    return e;
  }
  function makeIcon(d, viewBox, size) {
    var NS = "http://www.w3.org/2000/svg";
    var svg = document.createElementNS(NS, "svg");
    svg.setAttribute("viewBox", viewBox);
    svg.setAttribute("width", size || "100%");
    svg.setAttribute("height", size || "100%");
    var path = document.createElementNS(NS, "path");
    path.setAttribute("fill", "currentColor");
    path.setAttribute("d", d);
    svg.append(path);
    return svg;
  }

  // "Add to queue" in a hover preview, below YouTube's buttons for sound and captions, as it
  // once was. It chooses that in the card's menu, so YouTube does what it always does: the
  // video goes to the end of the queue, or opens the miniplayer if nothing is in it.
  function previewMenu() {
    var preview = document.getElementById("inline-preview-player"), data = preview && preview.getVideoData && preview.getVideoData();
    return data && menuOf(cardOf(data.video_id));
  }
  function addQueueButton(preview) {
    var box = preview.closest("ytd-video-preview"), list = box && box.querySelector(".ytInlinePlayerControlsTopRightControls");
    // (YouTube's own buttons for the queue or Watch later, where it has them, are of this kind)
    if (!list || list.querySelector(".ytx-queue-button, button-view-model, toggle-button-view-model")) return;
    if (!/^en/i.test(root().lang) || !previewMenu()) return; // (see addToQueue)
    var round = el("div", "ytInlinePlayerControlsTopRightControlsCircleButton"), middle = el("div", "ytInlinePlayerControlsButtonIcon");
    var btn = el("button", "ytx-queue-button");
    btn.type = "button";
    btn.title = btn.ariaLabel = "Add to queue";
    btn.append(makeIcon("M14 10H3v2h11v-2zm0-4H3v2h11V6zm4 8v-4h-2v4h-4v2h4v4h2v-4h4v-2h-4zM3 16h7v-2H3v2z", "0 0 24 24", "24"));
    middle.append(btn);
    round.append(middle);
    list.append(round);
  }
  async function queuePreview() {
    var menu = previewMenu();
    if (!menu) return;
    root().setAttribute("data-ytx-queueing", "");
    try { await addToQueue(menu); } finally { root().removeAttribute("data-ytx-queueing"); }
  }
  window.addEventListener("playing", function (e) {
    var preview = e.target.closest && e.target.closest("#inline-preview-player");
    // (YouTube puts its buttons there about when the video starts)
    if (preview) [0, 300, 1000].forEach(function (ms) { setTimeout(function () { addQueueButton(preview); }, ms); });
  }, true);

  // Miniplayer button in the watch page's control bar, next to fullscreen.
  function addMiniButton() {
    var p = player(), fs = p && p.querySelector(".ytp-fullscreen-button");
    if (!fs || fs.parentElement.querySelector(".ytx-mini-button")) return;
    var btn = el("button", "ytp-button ytx-mini-button");
    btn.title = btn.ariaLabel = "Miniplayer (i)";
    btn.style.color = "#fff";
    // Draw the icon the way the fullscreen button next to it is drawn. YouTube's newer
    // player pads a 24 px icon inside each button; a full-size icon there sat 12 px
    // right and 8 px low. The older player fills the button with a 36-unit icon.
    var ref = fs.querySelector("svg");
    if (ref && ref.getAttribute("viewBox") === "0 0 24 24") {
      btn.append(makeIcon("M19 7h-8v6h8V7zm2-4H3c-1.1 0-2 .9-2 2v14c0 1.1.9 1.98 2 1.98h18c1.1 0 2-.88 2-1.98V5c0-1.1-.9-2-2-2zm0 16.01H3V4.98h18v14.03z",
        "0 0 24 24", ref.getAttribute("width") || "24"));
    } else {
      btn.append(makeIcon("M25 17h-8v6h8v-6zm4 8V11c0-1.1-.9-2-2-2H9c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h18c1.1 0 2-.9 2-2zm-2 0H9V11h18v14z", "0 0 36 36"));
    }
    fs.before(btn);
  }

  // Watch later pop-out: a top-bar button listing your Watch later videos; click one to queue it.
  var wlStyle = el("style");
  wlStyle.textContent =
    ".ytx-queue-button { display: block; width: 48px; height: 48px; padding: 12px; border: 0; background: none; color: inherit; cursor: pointer; }\n" +
    "html:not([data-ytx-wlpanel]) .ytx-wl-button { display: none !important; }\n" +
    ".ytx-wl-button { width: 40px; height: 40px; padding: 8px; margin-right: 8px; border: 0; border-radius: 50%; background: none; color: var(--yt-spec-text-primary); cursor: pointer; }\n" +
    ".ytx-wl-button:hover { background: var(--yt-spec-10-percent-layer); }\n" +
    ".ytx-wl { position: fixed; z-index: 9999; width: 400px; max-height: 70vh; display: flex; flex-direction: column; background: var(--yt-spec-menu-background, var(--yt-spec-base-background)); color: var(--yt-spec-text-primary); border-radius: 12px; box-shadow: 0 4px 32px rgba(0,0,0,.4); font: 14px Roboto, Arial, sans-serif; overflow: hidden; }\n" +
    ".ytx-wl-head { padding: 12px 16px; font-size: 16px; font-weight: 500; border-bottom: 1px solid var(--yt-spec-10-percent-layer); }\n" +
    ".ytx-wl-list { overflow-y: auto; padding: 8px 0; }\n" +
    ".ytx-wl-empty { padding: 16px; color: var(--yt-spec-text-secondary); }\n" +
    ".ytx-wl-row { display: flex; gap: 12px; width: 100%; padding: 6px 16px; border: 0; background: none; color: inherit; text-align: left; cursor: pointer; font: inherit; position: relative; }\n" +
    ".ytx-wl-row:hover { background: var(--yt-spec-10-percent-layer); }\n" +
    ".ytx-wl-row img { width: 120px; height: 68px; flex: none; object-fit: cover; border-radius: 8px; }\n" +
    ".ytx-wl-title { display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; font-weight: 500; }\n" +
    ".ytx-wl-meta { margin-top: 4px; font-size: 12px; color: var(--yt-spec-text-secondary); }\n" +
    ".ytx-wl-queued::after { content: 'Queued'; position: absolute; left: 22px; bottom: 12px; padding: 1px 6px; border-radius: 4px; background: rgba(0,0,0,.8); color: #fff; font-size: 12px; }\n";
  withRoot(function (r) { r.append(wlStyle); });

  async function fetchWatchLater() {
    var html = await (await fetch("/playlist?list=WL")).text();
    var m = html.match(/var ytInitialData = (\{.*?\});<\/script>/s);
    if (!m) return [];
    var found = [];
    (function walk(o) {
      if (!o || typeof o !== "object") return;
      for (var k in o) k === "playlistVideoRenderer" ? found.push(o[k]) : walk(o[k]);
    })(JSON.parse(m[1]));
    // First page only (~100 videos).
    return found.map(function (v) {
      var runs = function (x) { return x && x.runs && x.runs[0] && x.runs[0].text; };
      var items = v.menu && v.menu.menuRenderer && v.menu.menuRenderer.items || [];
      return {
        id: v.videoId,
        title: runs(v.title) || "",
        meta: [runs(v.shortBylineText), v.lengthText && v.lengthText.simpleText].filter(Boolean).join(" · "),
        // YouTube's own "Add to queue" command for this video, straight from its menu data.
        queue: items.map(function (i) { return i.menuServiceItemRenderer && i.menuServiceItemRenderer.serviceEndpoint; })
          .find(function (ep) { var a = ep && ep.signalServiceEndpoint && ep.signalServiceEndpoint.actions; return a && a[0] && a[0].addToPlaylistCommand; }),
      };
    });
  }

  function runCommand(cmd) {
    var app = document.querySelector("ytd-app");
    app.dispatchEvent(new CustomEvent("yt-action", {
      bubbles: true, composed: true,
      detail: { actionName: "yt-service-request", args: [app, cmd], returnValue: [] },
    }));
  }

  async function queueVideo(v) {
    var hadMini = miniActive();
    runCommand(v.queue);
    if (hadMini) return; // just added to the end of the queue
    var p = await waitFor(function () { var q = player(); return q && q.getVideoData && q.getVideoData().video_id === v.id && q; }, 5000);
    if (p) p.playVideo();
    else location.href = "/watch?v=" + encodeURIComponent(v.id); // miniplayer didn't open: just watch it
  }

  var wlPanel = null;
  function closeWatchLater() {
    if (wlPanel) wlPanel.remove();
    wlPanel = null;
  }
  async function openWatchLater(btn) {
    var r = btn.getBoundingClientRect();
    var panel = wlPanel = el("div", "ytx-wl");
    panel.style.top = r.bottom + 8 + "px";
    panel.style.right = Math.max(8, innerWidth - r.right) + "px";
    var list = el("div", "ytx-wl-list");
    list.append(el("div", "ytx-wl-empty", "Loading…"));
    panel.append(el("div", "ytx-wl-head", "Watch later"), list);
    document.body.append(panel);

    var videos = await fetchWatchLater().catch(function () { return []; });
    list.replaceChildren();
    if (!videos.length) list.append(el("div", "ytx-wl-empty", "Nothing in Watch later (or not signed in)."));
    videos.forEach(function (v) {
      var row = el("button", "ytx-wl-row");
      row.title = "Add to queue";
      var img = el("img");
      img.src = "https://i.ytimg.com/vi/" + encodeURIComponent(v.id) + "/mqdefault.jpg";
      img.loading = "lazy";
      var info = el("div");
      info.append(el("div", "ytx-wl-title", v.title), el("div", "ytx-wl-meta", v.meta));
      row.append(img, info);
      row.addEventListener("click", function () {
        if (!v.queue || row.classList.contains("ytx-wl-queued")) return;
        row.classList.add("ytx-wl-queued");
        queueVideo(v);
      });
      list.append(row);
    });
  }

  function addWatchLaterButton() {
    var buttons = document.querySelector("ytd-masthead #end #buttons");
    if (!buttons || buttons.querySelector(".ytx-wl-button")) return;
    var btn = el("button", "ytx-wl-button");
    btn.title = btn.ariaLabel = "Watch later";
    btn.append(makeIcon("M11.99 2C6.47 2 2 6.48 2 12s4.47 10 9.99 10C17.52 22 22 17.52 22 12S17.52 2 11.99 2zM12 20c-4.42 0-8-3.58-8-8s3.58-8 8-8 8 3.58 8 8-3.58 8-8 8zm.5-13H11v6l5.25 3.15.75-1.23-4.5-2.67z", "0 0 24 24"));
    btn.addEventListener("click", function () { wlPanel ? closeWatchLater() : openWatchLater(btn); });
    buttons.prepend(btn);
  }
  // Close on a click outside the panel, or Escape.
  window.addEventListener("click", function (e) {
    if (wlPanel && !(e.target.closest && e.target.closest(".ytx-wl, .ytx-wl-button"))) closeWatchLater();
  }, true);
  window.addEventListener("keydown", function (e) { if (e.key === "Escape") closeWatchLater(); });

  document.addEventListener("yt-navigate-finish", function () {
    addWatchLaterButton();
    if (location.pathname === "/watch") {
      if (on("controls")) addMiniButton();
      if (pending) {
        pending = false;
        toggleMini();
      } else if (fsFromMini) {
        setTimeout(function () { var p = player(), b = p && p.querySelector(".ytp-fullscreen-button"); if (b) b.click(); }, 300);
      }
    } else {
      clearPending();
      // Back from the watch page: YouTube jumps to the top, so put the scroll back.
      if (restoreY !== null && !fsFromMini) {
        var y = restoreY;
        restoreY = null;
        requestAnimationFrame(function () { scrollTo(0, y); });
      }
    }
  });
})();
