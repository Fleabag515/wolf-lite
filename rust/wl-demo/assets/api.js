// How WolfLite's own pages ask WolfLite for something: wlAsk('/api/tabs').then(r => r.json()).
// Where they don't come from a port, their requests carry a key that only they know (own.rs):
// it is written into the tag that loads this.
(() => {
  const key = document.currentScript.dataset.key;
  window.wlAsk = (path, o) => fetch(path, key ? { ...o, headers: { ...(o && o.headers), 'X-Wolf-Key': key } } : o);

  // Passwords never go that way (on Windows other programs can reach it), but straight to the
  // program: wlVault('list', { filter: '' }). It answers only the toolbar, /passwords and /import
  // (passwords.rs in wolf-shell). Fails with an error that has a `kind` and a text to show.
  const linux = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.wlVault;
  const windows = !linux && window.chrome && window.chrome.webview;
  const waiting = new Map();
  let last = 0;
  if (windows) window.addEventListener('message', (e) => {
    const d = e.data;
    if (e.source !== window || e.origin !== location.origin || !d || !d.wlVault) return;
    const done = waiting.get(d.wlVault);
    waiting.delete(d.wlVault);
    if (done) done(d.text);
  });
  const send = (what) => {
    if (linux) return linux.postMessage(JSON.stringify({ ...what, pageKey: key }));
    if (!windows) return Promise.reject(new Error('Passwords are only there in WolfLite itself.'));
    return new Promise((done) => { waiting.set(++last, done); windows.postMessage('wlvault' + JSON.stringify({ ...what, i: last })); });
  };
  window.wlVault = async (c, more) => {
    const r = JSON.parse(await send({ ...more, c }));
    if (r.error) throw Object.assign(new Error(r.error.text), r.error);
    return r;
  };
})();

// Where these pages may link to: a website, an empty page, or another one of them. They all use
// this, so what is a link on one page is a link on every page.
(() => {
  // (the same list as in own.rs)
  const PAGES = ['/start', '/history', '/settings', '/about', '/import', '/bookmarks', '/addons', '/passwords'];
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

// What is dragged onto one of WolfLite's own pages may come from a website. Left alone, the engine
// would run a script that was dropped as a link, right here where it may ask WolfLite for anything,
// or show another page in place of this one. So whatever the page has not taken itself is refused;
// only text may still go into a field that you type in.
(() => {
  const typing = 'textarea, input:not([type]), input[type=text], input[type=search], input[type=url]';
  const refuse = (e) => {
    const t = e.target;
    if (e.defaultPrevented || t.matches && t.matches(typing) && !t.readOnly && !t.disabled) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = 'none';
  };
  for (const what of ['dragenter', 'dragover', 'drop']) {
    // (Added again each time: it has to come after everything the page itself listens with.)
    window.addEventListener(what, () => { window.removeEventListener(what, refuse); window.addEventListener(what, refuse); }, true);
  }
})();
