// How WolfLite's own pages ask WolfLite for something: wlAsk('/api/tabs').then(r => r.json()).
// Where they don't come from a port, their requests carry a key that only they know (own.rs):
// it is written into the tag that loads this.
(() => {
  const key = document.currentScript.dataset.key;
  window.wlAsk = (path, o) => fetch(path, key ? { ...o, headers: { ...(o && o.headers), 'X-Wolf-Key': key } } : o);
})();
// The request that searches for this text. (Half characters can't be encoded, and no search
// engine takes more than about this much.)
window.wlSearchPath = (text) => '/api/search?q=' + encodeURIComponent([...text.trim().replace(/\p{Cs}/gu, '')].slice(0, 1000).join(''));
