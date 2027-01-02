// Which of YouTube's looks cost how much while scrolling? Each style is tried in turn, on the same page,
// four times. (SHIM_JS=compare.js python3 litewolf.py ...) Each answer: frames/median/p95 in ms.
;(function () { if (window.top !== window || location.hostname !== 'www.youtube.com' || location.pathname !== '/' || window.__wlm) return; window.__wlm = 1;
var sleep = function (ms) { return new Promise(function (r) { setTimeout(r, ms); }); }, raf = function () { return new Promise(function (r) { requestAnimationFrame(r); }); };
var GLASS = '#frosted-glass { backdrop-filter: none !important; background: #fff !important; }', CARDS = 'ytd-rich-item-renderer { content-visibility: auto; contain-intrinsic-size: auto 320px auto 280px; }';
var looks = { asis: '', noglass: GLASS, cards: CARDS, both: GLASS + CARDS }, out = {};
addEventListener('load', async function () {
  await sleep(4000); scrollTo(0, 2500); await sleep(3000); scrollTo(0, 4500); await sleep(3000);
  var st = document.createElement('style'); document.head.append(st);
  for (var k = 0; k < 4; k++) for (var n in looks) {
    st.textContent = looks[n]; await sleep(300);
    var a = [], y = 4000, t, l; scrollTo(0, y); await raf(); await raf(); t = l = performance.now();
    while (performance.now() - t < 1600) { y -= 30; if (y < 200) y = 4000; scrollTo(0, y); await raf(); var now = performance.now(); a.push(Math.round(now - l)); l = now; }
    a.sort(function (p, q) { return p - q; }); (out[n] = out[n] || []).push([a.length, a[a.length >> 1], a[Math.floor(a.length * .95)]].join('/'));
  }
  out.nodes = document.querySelectorAll('*').length;
  var text = JSON.stringify(out), i = 0, m = Math.ceil(text.length / 140); window.__done = text;
  setInterval(function () { var p = i++ % m; document.title = 'WLM' + p + '/' + m + ':' + text.slice(p * 140, p * 140 + 140) + '~'; }, 400);
}); })();
