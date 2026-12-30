// How WolfLite's own pages ask WolfLite for something: wlAsk('/api/tabs').then(r => r.json()).
// Their requests carry a key that only they know (own.rs): it is written into the tag that loads
// this, or (Windows) the shell gives it to the page.
(() => {
  const key = document.currentScript.dataset.key || window.WL_KEY;
  window.wlAsk = (path, o) => fetch(path, key ? { ...o, headers: { ...(o && o.headers), 'X-Wolf-Key': key } } : o);
})();
