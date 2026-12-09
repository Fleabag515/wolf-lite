// Live check only (probe=1). Injected BEFORE WolfLite's page scripts, so its hooks sit
// underneath theirs: it sees each request as it leaves (with WolfLite's flag) and each
// reply as YouTube sent it (before WolfLite cleans it). Only field names, sizes and
// video ids are recorded, never a request's contents (those hold your address and
// YouTube's visitor id).
(function () {
  if (location.hostname !== "www.youtube.com" || window.__probe) return;
  var log = [];
  Object.defineProperty(window, "__probe", { value: log });
  JSON.stringify = new Proxy(JSON.stringify, { apply: function (t, self, a) {
    try {
      var o = a[0];
      if (o && typeof o === "object" && o.context && o.context.client && (o.videoId || o.playerRequest)) {
        var r = o.playerRequest || o, pc = r.playbackContext && r.playbackContext.contentPlaybackContext;
        // which request it is shows in its field names (never their values)
        var kind = o.playerRequest ? (o.watchNextRequest ? "get_watch" : "with a player request") : pc ? "player" : "other";
        log.push("request  " + kind + " for " + r.videoId + ", params " + (r.params === undefined ? "none" : String(r.params).slice(0, 24)) +
          ", client " + o.context.client.clientName + (kind === "player" || kind === "get_watch" ? "" : ", fields [" + Object.keys(o) + "]"));
      }
    } catch (e) {}
    return Reflect.apply(t, self, a);
  } });
  window.fetch = new Proxy(window.fetch, { apply: function (t, self, a) {
    var p = Reflect.apply(t, self, a);
    try {
      var req = a[0], u = typeof req === "string" ? req : (req && req.url) || "";
      var m = /\/youtubei\/v1\/(player\/ad_break|player|get_watch)\b/.exec(u);
      if (m) return p.then(function (res) {
        try {
          res.clone().text().then(function (text) {
            var fields = ["adPlacements", "adSlots", "playerAds"].filter(function (k) { return text.indexOf('"' + k + '"') >= 0; });
            var status = /"playabilityStatus":\{"status":"(\w+)"/.exec(text), video = /"videoDetails":\{"videoId":"([\w-]+)"/.exec(text);
            // YouTube's made-up test: asked as if for video data, answered from a data: address
            log.push((/^data:/.test(res.url) ? "made-up test reply" : "reply    " + m[1]) + " as sent: " + Math.round(text.length / 1024) + " KB" +
              (video ? ", video " + video[1] : "") + (status ? ", " + status[1] : "") + ", ad fields [" + fields + "]");
          });
        } catch (e) {}
        return res;
      });
    } catch (e) {}
    return p;
  } });
})();
