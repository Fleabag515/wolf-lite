// Live check only (probe=1). Injected AFTER WolfLite's page scripts, so its hook sits
// on top of theirs: it sees each reply the way YouTube's own page reads it. A real
// reply must have no ad fields left; YouTube's made-up test reply must still have all
// of its own, or YouTube knows something edited it.
(function () {
  if (location.hostname !== "www.youtube.com" || !window.__probe || window.__probeOutside) return;
  window.__probeOutside = 1;
  var log = window.__probe;
  window.fetch = new Proxy(window.fetch, { apply: function (t, self, a) {
    var p = Reflect.apply(t, self, a);
    try {
      var req = a[0], u = typeof req === "string" ? req : (req && req.url) || "";
      var m = /\/youtubei\/v1\/(player|get_watch)\b/.exec(u);
      if (m) return p.then(function (res) {
        try {
          var madeUp = /^data:/.test(res.url);
          res.clone().text().then(function (text) {
            var fields = ["adPlacements", "adSlots", "playerAds"].filter(function (k) { return text.indexOf('"' + k + '"') >= 0; });
            log.push((madeUp ? "made-up test reply" : "reply    " + m[1]) + " as the page reads it: ad fields [" + fields + "]" +
              (madeUp ? (fields.length ? " (untouched, good)" : " (EDITED: YouTube can tell)") : (fields.length ? " (ADS LEFT IN)" : " (clean)")));
          });
        } catch (e) {}
        return res;
      });
    } catch (e) {}
    return p;
  } });
})();
