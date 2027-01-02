// How LiteWolf's own pages ask LiteWolf for something: wlAsk('/api/tabs').then(r => r.json()).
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
    if (!windows) return Promise.reject(new Error('Passwords are only there in LiteWolf itself.'));
    return new Promise((done) => { waiting.set(++last, done); windows.postMessage('wlvault' + JSON.stringify({ ...what, i: last })); });
  };
  window.wlVault = async (c, more) => {
    const r = JSON.parse(await send({ ...more, c }));
    if (r.error) throw Object.assign(new Error(r.error.text), r.error);
    return r;
  };
  // Says in a form (`say`) what went wrong. After a wrong master password its field has the cursor
  // again, and this lasts until the next try counts: the seconds are counted down meanwhile.
  window.wlWait = async (e, form, say) => {
    const seconds = e.more && e.more.seconds, end = performance.now() + seconds * 1000, field = form.querySelector('input[type=password]');
    if (!seconds) return say(e.message);
    if (field) { field.focus(); field.select(); }
    for (let s = seconds; s > 0; s = Math.ceil((end - performance.now()) / 1000)) {
      if (!form.isConnected) return;
      say(e.message.replace(/\d+ seconds?/, s === 1 ? '1 second' : s + ' seconds'));
      await new Promise((r) => setTimeout(r, Math.max(10, end - performance.now() - (s - 1) * 1000)));
    }
    if (form.isConnected) say(e.kind === 'wrong' ? 'That is not the master password.' : 'You can try again now.');
  };
  // The recovery key that is in a file: the text file it was saved in, or a picture of its QR code.
  window.wlKeyFrom = async (file) => {
    if (!file.type.startsWith('image/') && !/\.(png|jpe?g|webp|gif|bmp|heic|heif|avif)$/i.test(file.name)) return (await wlVault('find_key', { text: file.size > 100000 ? '' : await file.text() })).key;
    const img = new Image(), url = URL.createObjectURL(file);
    try {
      img.src = url;
      try { await img.decode(); } catch { throw new Error("LiteWolf can't open this kind of picture. A PNG or JPEG works, for example a screenshot of it."); }
      const scale = Math.min(1, 1600 / Math.max(img.naturalWidth, img.naturalHeight)), c = document.createElement('canvas');
      const w = c.width = Math.max(1, Math.round(img.naturalWidth * scale)), h = c.height = Math.max(1, Math.round(img.naturalHeight * scale)), g = c.getContext('2d');
      g.fillStyle = '#fff';   // (where the picture is transparent)
      g.fillRect(0, 0, w, h);
      g.drawImage(img, 0, 0, w, h);
      const d = g.getImageData(0, 0, w, h).data, grey = new Uint8Array(w * h);
      for (let i = 0; i < grey.length; i++) grey[i] = d[4 * i] * 0.3 + d[4 * i + 1] * 0.59 + d[4 * i + 2] * 0.11;
      let text = '';
      for (let i = 0; i < grey.length; i += 32768) text += String.fromCharCode(...grey.subarray(i, i + 32768));
      return (await wlVault('read_qr', { width: w, height: h, grey: btoa(text) })).key;
    } finally { URL.revokeObjectURL(url); }
  };
  // Makes up passwords: `box` has the length and what is in them, `make` makes another one. Each
  // change makes one too, and is remembered. `got` is told what was made.
  window.wlMaker = (got, failed) => {
    const box = document.createElement('div'), long = document.createElement('input'), says = document.createElement('b'), kinds = document.createElement('div'), on = {};
    const label = (cls, ...kids) => { const l = document.createElement('label'); l.className = cls; l.append(...kids); return l; };
    let turn = 0, known = false;
    const make = async (keep) => {
      const mine = ++turn, want = known ? { length: +long.value, ...Object.fromEntries(Object.entries(on).map(([k, i]) => [k, i.checked])), keep: keep === true } : {};
      try {
        const r = await wlVault('generate', want);
        if (mine !== turn) return;
        long.value = says.textContent = r.length;
        for (const k in on) on[k].checked = r[k];
        known = true;
        got(r.password);
      } catch (e) { failed(e); }
    };
    box.className = 'maker';
    kinds.className = 'kinds';
    Object.assign(long, { type: 'range', min: 8, max: 64, value: 20, oninput: () => { says.textContent = long.value; make(); }, onchange: () => make(true) });
    for (const [k, name] of [['upper', 'Capitals'], ['digits', 'Numbers'], ['symbols', 'Symbols']]) {
      const s = document.createElement('span'), knob = document.createElement('span');
      on[k] = Object.assign(document.createElement('input'), { type: 'checkbox', onchange: () => make(true) });
      s.className = 'switch';
      knob.className = 'slider';
      s.append(on[k], knob);
      kinds.append(label('', s, name));
    }
    box.append(label('long', 'Length', long, says), kinds);
    return { box, make };
  };
  // A field for the recovery key, with a button for such a file. `input` is where it goes.
  window.wlKeyField = (input) => {
    const box = document.createElement('div'), pick = document.createElement('input'), b = document.createElement('button'), says = document.createElement('div');
    box.className = 'keyfield';
    pick.type = 'file';
    pick.accept = 'image/*,.txt,text/plain';
    pick.hidden = true;
    b.type = 'button';
    b.className = 'btn secondary';
    b.textContent = 'Open text file or QR picture';
    says.className = 'hint';
    says.setAttribute('role', 'status');
    b.onclick = () => pick.click();
    pick.onchange = async () => {
      const file = pick.files[0];
      pick.value = '';
      if (!file) return;
      says.textContent = 'One moment…';
      try { input.value = await wlKeyFrom(file); says.textContent = 'Found the key in ' + file.name; } catch (e) { says.textContent = e.message; }
    };
    box.append(input, b, pick, says);
    return box;
  };
})();

// Where these pages may link to: a website, an empty page, or another one of them. They all use
// this, so what is a link on one page is a link on every page.
(() => {
  // (the same list as in own.rs)
  const PAGES = ['/start', '/history', '/settings', '/about', '/import', '/bookmarks', '/addons', '/passwords'];
  // The address of one of LiteWolf's own pages, as the engine writes it, or else ''. Only a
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

// What is dragged onto one of LiteWolf's own pages may come from a website. Left alone, the engine
// would run a script that was dropped as a link, right here where it may ask LiteWolf for anything,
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
