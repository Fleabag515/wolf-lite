// Measuring only. Keeps every video silent, and says in the page's title how the main one is doing.
;(function () {
  var P = HTMLMediaElement.prototype, real = Object.getOwnPropertyDescriptor(P, 'muted'), play = P.play, asked = new WeakMap();
  // (muted, not without sound: it is decoded and keeps the time as usual. The page is told what it set.)
  Object.defineProperty(P, 'muted', { configurable: true, enumerable: true, get: function () { return asked.get(this) || false; }, set: function (m) { asked.set(this, !!m); real.set.call(this, true); } });
  P.play = function () { real.set.call(this, true); return play.apply(this, arguments); };
  ['loadstart', 'play', 'playing', 'volumechange'].forEach(function (e) { addEventListener(e, function (x) { if (x.target instanceof HTMLMediaElement && !real.get.call(x.target)) real.set.call(x.target, true); }, true); });
  if (window.top !== window || !/^\/watch|^\/clip/.test(location.pathname)) return;
  var small = document.createElement('canvas'); small.width = 32; small.height = 18;
  var ctx = small.getContext('2d', { willReadFrequently: true }), before = null;
  // What the page itself can read of the picture: is it black, does it change?
  function look(v) {
    try { ctx.drawImage(v, 0, 0, 32, 18); var d = ctx.getImageData(0, 0, 32, 18).data, sum = 0, diff = 0;
      for (var i = 0; i < d.length; i++) if (i % 4 < 3) { sum += d[i]; if (before) diff += Math.abs(d[i] - before[i]); }
      before = d; return [Math.round(sum / 1728), +(diff / 1728).toFixed(1)];
    } catch (e) { return [-1, -1]; }
  }
  setInterval(function () {
    var v = document.querySelector('#movie_player video') || document.querySelector('video'), m = document.getElementById('movie_player'), o = { t: 0 };
    if (v) {
      if (v.paused && !v.ended) { var p = v.play(); if (p && p.catch) p.catch(function () {}); }
      var q = v.getVideoPlaybackQuality(), r = v.getBoundingClientRect(), s = {};
      try { s = m.getStatsForNerds(); } catch (e) {}
      o = { t: +v.currentTime.toFixed(2), at: Math.round(performance.now()), ready: v.readyState, size: v.videoWidth + 'x' + v.videoHeight, all: q.totalVideoFrames, lost: q.droppedVideoFrames, look: look(v),
        box: [r.left, r.top, r.width, r.height].map(Math.round), inner: [innerWidth, innerHeight], codec: String(s.codecs || '').split(' / ')[0].trim().slice(0, 12), ad: !!(m && m.classList.contains('ad-showing')), err: v.error ? v.error.code : 0, quiet: real.get.call(v) };
    }
    var e = document.querySelector('.ytp-error, yt-playability-error-supported-renderers'); if (e && e.offsetHeight) o.says = e.innerText.replace(/\s+/g, ' ').slice(0, 90);
    document.title = 'VID' + JSON.stringify(o) + '~';
  }, 500);
})();
