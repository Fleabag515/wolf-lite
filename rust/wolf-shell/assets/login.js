// Login forms in web pages: finds the fields, fills them in, and notices a login that you send.
//
// The shell runs this (passwords.rs) in a script world of its own. The page's scripts can't see
// or change anything here, but the page's elements are theirs: an element with the name of
// something (<input name="action">) stands in its way, and so the getters of the web engine
// itself are used. Nothing is filled unless the shell was told to by a click in the toolbar.
(() => {
  // (A page's element with this id would be found under the same name.)
  const there = Object.getOwnPropertyDescriptor(globalThis, "wlLogin");
  if (there && !there.configurable) return;

  const getter = (of, name) => { const g = Object.getOwnPropertyDescriptor(of.prototype, name).get; return (e) => g.call(e); };
  const actionOf = getter(HTMLFormElement, "action"), elementsOf = getter(HTMLFormElement, "elements");
  const activeOf = getter(Document, "activeElement"), rootOf = getter(Document, "documentElement");
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
  const all = (root, what) => [...(root instanceof Document || root.nodeType === 9 ? Document : DocumentFragment).prototype.querySelectorAll.call(root, what)];

  // Who the page is. A page that its server put in a sandbox (somebody's upload, on the site's own
  // host) has the address of the site, but isn't the site: then these two differ.
  const origin = (w = window) => w.origin === w.location.origin ? w.origin : "null";

  // The page, and the frames in it that are of the same origin. Others are left alone.
  function docs(from = window, out = []) {
    const doc = from.document;
    out.push(doc);
    for (const f of all(doc, "iframe, frame")) {
      try {
        const w = f.contentWindow;
        if (out.length < 30 && origin(w) === location.origin && w.document && visible(f)) docs(w, out);
      } catch {}
    }
    return out;
  }

  // Inputs in the order of the page, also those in open shadow trees.
  function inputs(root, out = [], deep = 0) {
    for (const e of all(root, "*")) {
      if (e.localName === "input") out.push(e);
      else if (deep < 8 && e.shadowRoot) inputs(e.shadowRoot, out, deep + 1);
    }
    return out;
  }

  // Can a person see it? Fields that are there but hidden are how pages take what you didn't
  // mean to give.
  function visible(el) {
    const win = el.ownerDocument.defaultView;
    if (!win || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 8 || r.height < 6) return false;
    if (r.right + win.scrollX <= 0 || r.bottom + win.scrollY <= 0 || r.left >= win.innerWidth) return false;
    let clear = 1;
    for (let e = el; e; e = e.assignedSlot || e.parentElement || (e.getRootNode() instanceof ShadowRoot ? e.getRootNode().host : null)) {
      const s = win.getComputedStyle(e);
      if (s.display === "none" || (e === el && s.visibility !== "visible")) return false;
      clear *= +s.opacity;
      if (clear < 0.1 || /opacity\(0(\.0\d*)?%?\)/.test(s.filter)) return false;
      if (/^(inset\((50|[6-9]\d|100)%|circle\(0|polygon\(0(px|%)? 0(px|%)?(, 0(px|%)? 0(px|%)?)+\))/.test(s.clipPath) || /^rect\((0|1)px, (0|1)px, (0|1)px, (0|1)px\)/.test(s.clip)) return false;
      if (e !== el && /hidden|clip/.test(s.overflow)) {
        const o = e.getBoundingClientRect();
        if (o.width < 8 || o.height < 6 || r.right <= o.left || r.left >= o.right || r.bottom <= o.top || r.top >= o.bottom) return false;
      }
    }
    return true;
  }

  const hints = (e) => (e.getAttribute("autocomplete") || "").toLowerCase().split(/\s+/);
  const has = (e, ...what) => what.some((w) => hints(e).includes(w));
  const words = (e) => [e.name, e.id, e.getAttribute("placeholder"), e.getAttribute("aria-label")].join(" ");
  const isText = (e) => /^(text|email|tel)$/.test(e.type) && !has(e, "one-time-code") && !/search|query|captcha|\botp\b/i.test(words(e));
  const isName = (e) => isText(e) && (has(e, "username", "email", "webauthn") || e.type === "email" || /user|login|log-in|mail|account|identifier|phone/i.test(words(e)));

  // The fields of a login in one document: `user`, `pass` (for a password you have) and `fresh`
  // (for a new one).
  function find(doc) {
    const fields = inputs(doc).filter((e) => !e.disabled && !e.readOnly && (e.type === "password" || isText(e)) && visible(e));
    let passes = fields.filter((e) => e.type === "password" && !has(e, "one-time-code"));
    // (With several forms: the one you are in.)
    let at = activeOf(doc);
    while (at && at.shadowRoot && at.shadowRoot.activeElement) at = at.shadowRoot.activeElement;
    const mine = passes.filter((e) => e.form && at && e.form === at.form);
    if (mine.length) passes = mine;
    else if (passes.length) passes = passes.filter((e) => e.form === passes[0].form);
    const isNew = (e) => has(e, "new-password"), now = passes.filter((e) => has(e, "current-password"));
    let fresh = passes.filter(isNew);
    if (!fresh.length && passes.length > 1) fresh = passes.filter((e) => !now.includes(e)).slice(now.length || passes.length < 3 ? 0 : 1);
    const pass = now[0] || passes.find((e) => !isNew(e)) || passes[0] || null;
    let names = fields.filter(isText);
    if (pass) {
      const before = names.filter((e) => e.form === pass.form && pass.compareDocumentPosition(e) & Node.DOCUMENT_POSITION_PRECEDING);
      const near = before.length ? before : names.filter((e) => e.form === pass.form);
      names = [...near.filter((e) => has(e, "username")), ...near.filter((e) => has(e, "email", "webauthn")), ...near.filter(isName).reverse(), ...near.reverse()];
    } else {
      names = names.filter(isName);
      if (names.includes(at)) names = [at];
    }
    return { doc, user: names[0] || null, pass, fresh };
  }

  // What a form for a new account calls itself: by its address, its button or its heading.
  const SIGN_UP = /sign[\s_-]*up|regist|\bjoin\b|(creat|open|new)\w*[\s_-]+((an?|your|my|new|free)[\s_-]+)*account|konto (erstellen|anlegen|eröffnen)|neues konto|inscri|crear (una )?cuenta|cr[ée]er (un |mon )?compte/i;
  const LOG_IN = /^\s*(log|sign)[\s_-]*(in|on)\b|^\s*(anmelden|einloggen|connexion|se connecter|iniciar sesi)/i;
  function signsUp(pass) {
    if (has(pass, "current-password")) return false;
    const form = pass.form, doc = pass.ownerDocument;
    let of = form || pass.parentElement;
    const buttons = form ? elementsOf(form) : all(doc, "button, input[type=submit]");
    const says = [...buttons].filter((b) => /^(submit|image|button)$/.test(b.type)).map((b) => b.localName === "button" ? b.textContent : b.value);
    if (says.some((t) => LOG_IN.test(t))) return false;
    // (The heading next to it: in the form, or in what is around it.)
    let heads = [];
    for (let i = 0; of && i < 5 && !heads.length; i++, of = of.parentElement) heads = [...of.getElementsByTagName("*")].filter((e) => /^(h[1-4]|legend)$/.test(e.localName));
    let to = "";
    try { if (form) to = new URL(actionOf(form), doc.baseURI).pathname; } catch {}
    return [to, location.pathname, location.hash, ...says, ...heads.map((h) => h.textContent)].some((t) => SIGN_UP.test(String(t).slice(0, 200)));
  }

  // Is this a field for a new password? "account": for a new account, as far as the page says so.
  function wantsNew(e) {
    if (e.localName !== "input" || e.type !== "password" || e.value || has(e, "one-time-code")) return "";
    const f = find(e.ownerDocument);
    if (f.fresh.includes(e)) return f.fresh.includes(f.pass) && signsUp(e) ? "account" : "change";
    return f.pass === e && !f.fresh.length && signsUp(e) ? "account" : "";
  }

  function found() {
    const each = docs().map(find);
    return each.find((f) => f.pass && activeOf(document) && f.doc !== document && activeOf(document).contentDocument === f.doc) || each.find((f) => f.pass) || each.find((f) => f.user) || null;
  }

  // Where the form sends it, as far as it says so: other origins than the page's own. (One that
  // a script sends can't be known.)
  function targets(f) {
    const form = (f.pass || f.fresh[0] || f.user).form, out = new Set();
    if (!form) return [];
    const to = (address) => {
      let u;
      try { u = new URL(address, form.ownerDocument.baseURI); } catch { return; }
      if (u.protocol === "javascript:" || u.origin === location.origin) return;
      out.add(/^https?:$/.test(u.protocol) ? u.origin : u.protocol);
    };
    to(actionOf(form));
    for (const b of elementsOf(form)) if (/^(submit|image)$/.test(b.type) && b.hasAttribute("formaction")) to(b.formAction);
    return [...out];
  }

  function put(e, text) {
    e.focus({ preventScroll: true });
    setValue.call(e, text);
    const { InputEvent, Event } = e.ownerDocument.defaultView;
    e.dispatchEvent(new InputEvent("input", { bubbles: true, composed: true, inputType: "insertReplacementText" }));
    e.dispatchEvent(new Event("change", { bubbles: true }));
  }

  // ---- what the toolbar lays over the page at a field (chrome.html), which the page hears nothing of

  // Where a field is in the page, in the page's own pixels. `full`: the page's width in these,
  // by which the shell knows how large they are (zoom). `out`: it is scrolled out of sight.
  function spot(e) {
    const r = e.getBoundingClientRect();
    let x = r.left, y = r.top, out = false;
    const unseen = (w) => x + r.width / 2 < 0 || x + r.width / 2 > w.innerWidth || y + r.height / 2 < 0 || y + r.height / 2 > w.innerHeight;
    let w = e.ownerDocument.defaultView;
    for (; w !== window; w = w.parent) {
      const f = w.frameElement, o = f.getBoundingClientRect(), s = f.ownerDocument.defaultView.getComputedStyle(f);
      out = out || unseen(w);
      x += o.left + f.clientLeft + parseFloat(s.paddingLeft), y += o.top + f.clientTop + parseFloat(s.paddingTop);
    }
    out = out || unseen(window);
    const v = window.visualViewport, pinched = v && Math.abs(v.scale - 1) > 0.01, k = pinched ? v.scale : 1;
    return { x: pinched ? (x - v.offsetLeft) * k : x, y: pinched ? (y - v.offsetTop) * k : y, w: r.width * k, h: r.height * k, full: pinched ? v.width * k : innerWidth, out };
  }

  // Says where the field is whenever that changes, and when it is gone. Gives what ends that.
  function track(e, moved, gone) {
    let last = JSON.stringify(spot(e)), soon = 0, missing = 0;
    const look = () => {
      soon = 0;
      const now = spot(e), text = JSON.stringify(now);
      if (text !== last) { last = text; moved(now); }
    };
    const later = () => { soon = soon || setTimeout(look, 40); };
    const wins = [];
    try { for (let w = e.ownerDocument.defaultView; ; w = w.parent) { wins.push(w); if (w === window) break; } } catch {}
    for (const w of wins) for (const what of ["scroll", "resize"]) w.addEventListener(what, later, { capture: true, passive: true });
    const timer = setInterval(() => {
      missing = visible(e) ? 0 : missing + 1;
      if (missing > 1) { stop(); gone(); } else if (!missing) look();
    }, 300);
    const stop = () => {
      clearInterval(timer), clearTimeout(soon);
      for (const w of wins) for (const what of ["scroll", "resize"]) w.removeEventListener(what, later, { capture: true });
    };
    return stop;
  }

  // Is this a field of a login that you have? "name" or "pass".
  function ofLogin(e) {
    if (e.localName !== "input" || e.value || !(e.type === "password" || isText(e))) return "";
    const f = find(e.ownerDocument);
    if (f.pass && (f.fresh.includes(f.pass) || wantsNew(f.pass))) return "";
    if (e === f.pass) return "pass";
    if (e !== f.user) return "";
    const form = e.form;
    return !f.pass && form && /subscri|newsletter/i.test([actionOf(form), form.id, form.textContent.slice(0, 500)].join(" ")) ? "" : "name";
  }

  // The list of logins is at this field (`field.e`) as far as this script knows. `listed`: it can be
  // seen, so that some keys are for it. `chosen`: one of its rows is marked. `had`: the field had it,
  // and doesn't get it again before the cursor was elsewhere.
  let field = null, listed = false, chosen = false, had = null, filling = false;
  function endField() {
    if (field) field.stop();
    field = null, listed = chosen = false;
  }

  let mark = "", say = null, timer = 0, madeIn = null;
  // Tells the shell when this field is gone, and no other one for a password has come. One that
  // was made up is watched as long as the page is there, and only another new one counts.
  function follow(pass, made) {
    if (!say) return;
    clearInterval(timer);
    const open = () => docs().some((d) => { const f = find(d); return made ? f.fresh.length : f.pass; });
    let n = 0, gone = 0;
    // (A button that shows the password turns the field into another one: it is still there.)
    timer = setInterval(() => {
      gone = !visible(pass) && !open() ? gone + 1 : 0;
      if (gone > 1) say({ w: "gone" });
      if (gone > 1 || ++n > 150 && !made) clearInterval(timer);
    }, 400);
  }
  // Runs `hear` for the page, and for its frames once the keyboard goes into one.
  function everywhere(hear) {
    const heard = new WeakSet();
    const listen = (win) => {
      if (heard.has(win.document)) return;
      heard.add(win.document);
      hear(win, win.document);
    };
    listen(window);
    window.addEventListener("blur", () => { for (const d of docs()) if (d !== document) listen(d.defaultView); });
  }
  const api = {
    // What is there? `as` is asked for again when filling: another page in this place, even one
    // of the same site, doesn't know it.
    look(as) {
      const f = found();
      mark = as;
      return { origin: origin(), user: !!(f && f.user), pass: !!(f && f.pass), fresh: f ? f.fresh.length : 0, name: f && f.user ? f.user.value : "", targets: f ? targets(f) : [] };
    },
    // `kind`: "login", or "new" for a password that is made up just now.
    fill(as, site, allowed, kind, user, password) {
      if (!as || as !== mark || origin() !== site || document.visibilityState !== "visible") return "moved";
      mark = "";
      const f = found();
      if (!f || (kind === "new" && !f.fresh.length && !f.pass)) return "none";
      if (targets(f).some((t) => !allowed.includes(t))) return "target";
      const what = kind === "new" ? (f.fresh.length ? f.fresh : [f.pass]).map((e) => [e, password]) : [[f.user, user], [f.pass, password]].filter(([e, text]) => e && text);
      if (!what.length) return "none";
      for (const [e] of what) {
        const r = e.getBoundingClientRect(), w = e.ownerDocument.defaultView;
        if (r.top < 0 || r.bottom > w.innerHeight) e.scrollIntoView({ block: "center", behavior: "instant" });
        if (!visible(e)) return "none";
      }
      // (Setting one runs the page's scripts, which may change the others.)
      filling = true;
      endField();
      for (const [e, text] of what) {
        if (e.type === "password" ? !visible(e) : text === password) continue;
        put(e, text);
        had = e;
      }
      filling = false;
      if (kind === "new") follow(madeIn = what[0][0], true);
      return f.pass || kind === "new" ? "done" : "name";
    },
    // The list of logins can be seen now, or not any more.
    listed(on) { listed = on && !!field; chosen = false; },
    // Tells the shell that the cursor is in a field of a login (if `lists`) or for a new password
    // (if `suggests`), where that is, what is typed there, and of the keys that are for the list.
    fields(send, lists, suggests) {
      const say = (what) => send(JSON.stringify({ origin: origin(), ...what }));
      let asked = null, stop = null;
      const look = (e) => {
        if (filling || !e || e.nodeType !== 1 || e === asked || e === had) return;
        const fresh = suggests && wantsNew(e);
        if (fresh) {
          if (stop) stop();
          asked = e;
          stop = track(e, (at) => say({ w: "fresh_at", at }), () => { asked = null; say({ w: "left" }); });
          return say({ w: "fresh", change: fresh === "change", at: spot(e) });
        }
        const kind = lists && ofLogin(e);
        if (!kind) return;
        endField();
        had = e;
        field = { e, stop: track(e, (at) => say({ w: "field_at", at }), () => { endField(); had = null; say({ w: "off" }); }) };
        say({ w: "field", pass: kind === "pass", typed: "", at: spot(e) });
      };
      // (The field keeps the cursor while the keyboard is with the toolbar.)
      const left = (doc) => setTimeout(() => {
        let at = activeOf(doc);
        while (at && at.shadowRoot && at.shadowRoot.activeElement) at = at.shadowRoot.activeElement;
        if (!had || had.ownerDocument !== doc || at === had) return;
        had = null;
        if (field) { endField(); say({ w: "off" }); }
      });
      say({ w: "new" });
      window.addEventListener("pageshow", (e) => { if (e.persisted) { endField(); had = asked = null; say({ w: "new" }); } });
      const keys = { ArrowDown: "down", ArrowUp: "up", Enter: "enter", Escape: "esc" };
      let down = "";
      everywhere((win, doc) => {
        win.addEventListener("focusin", (e) => look(e.composedPath()[0]), true);
        win.addEventListener("focusout", () => left(doc), true);
        win.addEventListener("input", (e) => {
          const on = e.composedPath()[0];
          if (!e.isTrusted) return;
          chosen = false;
          if (field && field.e === on) {
            if (on.type !== "password") return say({ w: "field", pass: false, typed: on.value.slice(0, 200), at: spot(on) });
            endField();
            say({ w: "off" });
          } else if (on === had && !on.value) { had = null; look(on); }
        }, true);
        win.addEventListener("keydown", (e) => {
          if (!e.isTrusted || e.isComposing) return;
          const key = Object.hasOwn(keys, e.key) && !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey ? keys[e.key] : "";
          if (listed && key && (key !== "enter" || chosen)) {
            e.preventDefault(), e.stopImmediatePropagation();
            down = e.key;
            if (e.repeat && key !== "down" && key !== "up") return;
            chosen = key === "down" || key === "up";
            say({ w: "key", key });
            if (key === "esc") endField();
          } else if (asked && e.key === "Escape") say({ w: "esc" });
        }, true);
        win.addEventListener("keyup", (e) => { if (down && e.key === down) { down = ""; e.stopImmediatePropagation(); } }, true);
        // (It may have the cursor from the start, when not all of the form is there yet.)
        const now = () => { if (doc.hasFocus()) look(activeOf(doc)); };
        if (doc.readyState === "complete") now(); else win.addEventListener("load", now, { once: true });
      });
    },
    // Tells the shell of a login that was sent, and when the page has moved on from it.
    watch(send) {
      let last = "";
      say = (what) => send(JSON.stringify({ origin: origin(), ...what }));
      const note = (doc) => {
        const f = find(doc);
        if (!f.pass) {
          if (f.user && f.user.value) say({ w: "name", user: last = f.user.value });
          return;
        }
        const pass = (f.fresh.find((e) => e.value) || f.pass), user = f.user && f.user.value || last;
        if (!pass.value) return;
        say({ w: "tried", user, password: pass.value });
        follow(pass, pass === madeIn);
      };
      const button = (e) => e.composedPath().find((x) => x.nodeType === 1 && (x.localName === "button" || x.localName === "a" || (x.localName === "input" && /^(submit|button|image)$/.test(x.type)) || x.getAttribute("role") === "button"));
      everywhere((win, doc) => {
        win.addEventListener("submit", (e) => { if (e.isTrusted) note(doc); }, true);
        win.addEventListener("click", (e) => { if (e.isTrusted && button(e)) note(doc); }, true);
        win.addEventListener("keydown", (e) => { if (e.isTrusted && e.key === "Enter" && !e.isComposing && e.composedPath()[0].localName === "input") note(doc); }, true);
      });
      const here = () => setTimeout(() => { const all = docs().map(find); say({ w: "here", pass: all.some((f) => f.pass), fresh: all.some((f) => f.fresh.length) }); }, 700);
      if (document.readyState === "complete") here(); else window.addEventListener("load", here, { once: true });
      window.addEventListener("pageshow", (e) => { if (e.persisted) here(); });
    },
  };
  Object.defineProperty(globalThis, "wlLogin", { value: Object.freeze(api) });
})();
