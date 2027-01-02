// Does a video play smoothly? Ten seconds of one on YouTube, and how many of its pictures were left out.
;(function(){ if (window.top !== window || location.hostname !== 'www.youtube.com' || location.pathname !== '/watch' || window.__wlv) return; window.__wlv = 1;
function say(o) { setInterval(function () { document.title = 'WLM0/1:' + JSON.stringify(o) + '~'; }, 300); }
var began = setInterval(function () { var v = document.querySelector('#movie_player video'); if (performance.now() > 30000) { clearInterval(began); return say({ video: 'did not play' }); }
  if (!v || v.paused || v.currentTime < 1) return; clearInterval(began);
  setTimeout(function () { var a = v.getVideoPlaybackQuality(), t = v.currentTime; setTimeout(function () { var b = v.getVideoPlaybackQuality(); say({ video: v.videoWidth + 'x' + v.videoHeight, seconds: +(v.currentTime - t).toFixed(1), pictures: b.totalVideoFrames - a.totalVideoFrames, dropped: b.droppedVideoFrames - a.droppedVideoFrames }); }, 10000); }, 3000); }, 200);
})();
