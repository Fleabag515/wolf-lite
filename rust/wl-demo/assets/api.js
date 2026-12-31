// How WolfLite's own pages ask WolfLite for something: wlAsk('/api/tabs').then(r => r.json()).
// Where they don't come from a port, their requests carry a key that only they know (own.rs):
// it is written into the tag that loads this.
(() => {
  const key = document.currentScript.dataset.key;
  window.wlAsk = (path, o) => fetch(path, key ? { ...o, headers: { ...(o && o.headers), 'X-Wolf-Key': key } } : o);
})();

// Where these pages may link to: a website, an empty page, or another one of them. They all use
// this, so what is a link on one page is a link on every page.
(() => {
  // (the same list as in own.rs)
  const PAGES = ['/start', '/history', '/settings', '/about', '/import', '/bookmarks', '/addons'];
  // The address of one of WolfLite's own pages, as the engine writes it, or else ''. Only a
  // known page counts: nothing under /api/, and no other host or port that looks like it.
  window.wlOwn = (u) => {
    let x;
    try { x = new URL(String(u).trim()); } catch { return ''; }
    // (the parser leaves the host of wolf:// in the case it was typed in)
    const here = x.protocol === location.protocol && x.host.toLowerCase() === location.host && !x.username && !x.password;
    return here && PAGES.includes(x.pathname) ? location.protocol + '//' + location.host + x.pathname + x.search + x.hash : '';
  };
  // The address for a link, or '#' if there is to be none.
  window.wlSafeUrl = (u) => /^(https?:\/\/|about:blank$)/i.test(String(u)) ? String(u) : wlOwn(u) || '#';
})();
